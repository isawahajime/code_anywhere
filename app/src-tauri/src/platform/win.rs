// Windows implementation.
//
// - Idle sleep: a dedicated thread re-asserts
//   SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) while active.
// - Lid-close sleep: two Scheduled Tasks (registered once with a single UAC
//   prompt) run a small PowerShell helper elevated:
//     anywhere-lid-on   -> back up the current lid action, then set "do nothing"
//     anywhere-lid-off  -> restore the backed-up lid action
//   The backup file lives in %LOCALAPPDATA%\anywhere and is shared with the
//   anywhere CLI, so both stay consistent.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const LIDCTL_PS1: &str = r#"param([Parameter(Position=0)][string]$Mode = '')
$ErrorActionPreference = 'Stop'
$StateDir = Join-Path $env:LOCALAPPDATA 'anywhere'
$BackupFile = Join-Path $StateDir 'lid-backup.json'
New-Item -ItemType Directory -Force -Path $StateDir | Out-Null

function Get-LidAction {
    $ErrorActionPreference = 'Continue'
    $out = & powercfg /query SCHEME_CURRENT SUB_BUTTONS LIDACTION 2>$null
    $ac = $null; $dc = $null
    foreach ($line in $out) {
        if ($null -eq $ac -and $line -match 'AC.*(0x[0-9a-fA-F]+)') { $ac = [Convert]::ToInt32($Matches[1], 16) }
        elseif ($null -eq $dc -and $line -match 'DC.*(0x[0-9a-fA-F]+)') { $dc = [Convert]::ToInt32($Matches[1], 16) }
    }
    return @{ AC = $ac; DC = $dc }
}

switch ($Mode) {
    'on' {
        $lid = Get-LidAction
        if (-not (Test-Path $BackupFile)) {
            @{ ac = $lid.AC; dc = $lid.DC; savedAt = (Get-Date -Format 'o') } |
                ConvertTo-Json | Set-Content -Path $BackupFile
        }
        powercfg /setacvalueindex SCHEME_CURRENT SUB_BUTTONS LIDACTION 0
        powercfg /setdcvalueindex SCHEME_CURRENT SUB_BUTTONS LIDACTION 0
        powercfg /setactive SCHEME_CURRENT
    }
    'off' {
        if (Test-Path $BackupFile) {
            $b = Get-Content $BackupFile -Raw | ConvertFrom-Json
            powercfg /setacvalueindex SCHEME_CURRENT SUB_BUTTONS LIDACTION ([int]$b.ac)
            powercfg /setdcvalueindex SCHEME_CURRENT SUB_BUTTONS LIDACTION ([int]$b.dc)
            powercfg /setactive SCHEME_CURRENT
            Remove-Item -Path $BackupFile -Force
        }
    }
}
"#;

const SETUP_PS1: &str = r#"$ErrorActionPreference = 'Stop'
$lidctl = Join-Path $env:LOCALAPPDATA 'anywhere\lidctl.ps1'
foreach ($mode in 'on', 'off') {
    $action = New-ScheduledTaskAction -Execute 'powershell.exe' `
        -Argument "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$lidctl`" $mode"
    $principal = New-ScheduledTaskPrincipal `
        -UserId ([System.Security.Principal.WindowsIdentity]::GetCurrent().Name) `
        -LogonType Interactive -RunLevel Highest
    $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
        -ExecutionTimeLimit (New-TimeSpan -Minutes 5)
    Register-ScheduledTask -TaskName "anywhere-lid-$mode" -Action $action -Principal $principal `
        -Settings $settings -Force | Out-Null
}
"#;

fn hidden(cmd: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut c = Command::new(cmd);
    c.creation_flags(CREATE_NO_WINDOW);
    c.stdout(Stdio::null());
    c.stderr(Stdio::null());
    c
}

fn state_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("anywhere")
}

fn backup_file() -> PathBuf {
    state_dir().join("lid-backup.json")
}

fn task_exists(name: &str) -> bool {
    hidden("schtasks")
        .args(["/query", "/tn", name])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn run_task(name: &str) -> Result<(), String> {
    let ok = hidden("schtasks")
        .args(["/run", "/tn", name])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        Ok(())
    } else {
        Err(format!("タスク {name} を実行できませんでした"))
    }
}

fn wait_for(mut cond: impl FnMut() -> bool, timeout_ms: u64) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    while std::time::Instant::now() < deadline {
        if cond() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    cond()
}

pub struct KeepAwake {
    stop: Arc<AtomicBool>,
}

impl KeepAwake {
    pub fn start() -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            use windows::Win32::System::Power::{
                SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
            };
            while !flag.load(Ordering::Relaxed) {
                unsafe {
                    SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
                }
                // Re-assert every ~30s; poll the stop flag every 500ms.
                for _ in 0..60 {
                    if flag.load(Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
            }
            unsafe {
                SetThreadExecutionState(ES_CONTINUOUS);
            }
        });
        Ok(Self { stop })
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub fn setup_done() -> bool {
    state_dir().join("lidctl.ps1").exists()
        && task_exists("anywhere-lid-on")
        && task_exists("anywhere-lid-off")
}

pub fn run_setup() -> Result<(), String> {
    let dir = state_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("lidctl.ps1"), LIDCTL_PS1).map_err(|e| e.to_string())?;
    let setup_path = dir.join("setup-tasks.ps1");
    std::fs::write(&setup_path, SETUP_PS1).map_err(|e| e.to_string())?;

    // One UAC prompt: run the task-registration script elevated and wait.
    let command = format!(
        "Start-Process -FilePath 'powershell.exe' -Verb RunAs -Wait -ArgumentList \
         '-NoProfile','-ExecutionPolicy','Bypass','-WindowStyle','Hidden','-File','{}'",
        setup_path.display()
    );
    let _ = hidden("powershell.exe")
        .args(["-NoProfile", "-Command", &command])
        .status();

    if setup_done() {
        Ok(())
    } else {
        Err("セットアップを完了できませんでした（管理者の許可がキャンセルされた可能性があります）".into())
    }
}

pub fn lid_disable() -> Result<(), String> {
    run_task("anywhere-lid-on")?;
    if wait_for(|| lid_disabled() == Some(true), 10_000) {
        Ok(())
    } else {
        Err("フタを閉じたときの設定を変更できませんでした".into())
    }
}

pub fn lid_restore() -> Result<(), String> {
    if !task_exists("anywhere-lid-off") {
        return Err("復元タスクが見つかりません。セットアップをやり直してください".into());
    }
    run_task("anywhere-lid-off")?;
    if wait_for(|| !backup_file().exists(), 10_000) {
        Ok(())
    } else {
        Err("元の電源設定への復元を確認できませんでした".into())
    }
}

pub fn lid_disabled() -> Option<bool> {
    let out = hidden("powercfg")
        .stdout(Stdio::piped())
        .args(["/query", "SCHEME_CURRENT", "SUB_BUTTONS", "LIDACTION"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    // Locale-safe: only the two "current index" lines contain a 0x-prefixed
    // value, and they contain "AC" / "DC" in every Windows language.
    let text = String::from_utf8_lossy(&out.stdout);
    let (mut ac, mut dc) = (None, None);
    for line in text.lines() {
        if let Some(v) = hex_value(line) {
            if ac.is_none() && line.contains("AC") {
                ac = Some(v);
            } else if dc.is_none() && line.contains("DC") {
                dc = Some(v);
            }
        }
    }
    match (ac, dc) {
        (Some(a), Some(d)) => Some(a == 0 && d == 0),
        _ => None,
    }
}

fn hex_value(line: &str) -> Option<u32> {
    let idx = line.find("0x")?;
    let hex: String = line[idx + 2..]
        .chars()
        .take_while(|c| c.is_ascii_hexdigit())
        .collect();
    if hex.is_empty() {
        return None;
    }
    u32::from_str_radix(&hex, 16).ok()
}

pub fn power_info() -> (String, Option<u8>) {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut sps = SYSTEM_POWER_STATUS::default();
    let ok = unsafe { GetSystemPowerStatus(&mut sps).is_ok() };
    if !ok {
        return ("不明".into(), None);
    }
    let source = if sps.ACLineStatus == 1 {
        "AC電源"
    } else {
        "バッテリー"
    };
    let percent = if sps.BatteryLifePercent <= 100 {
        Some(sps.BatteryLifePercent)
    } else {
        None
    };
    (source.to_string(), percent)
}

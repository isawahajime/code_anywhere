// Windows implementation.
//
// - Idle sleep: a dedicated thread re-asserts
//   SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) while active.
// - Lid-close sleep: the power scheme's LIDACTION, which only an administrator
//   may change. Setup registers two Scheduled Tasks (one UAC prompt, once)
//   that run THIS executable elevated, on demand:
//
//       anywhere-lid-on   ->  anywhere.exe --lid on  "<state dir>"
//       anywhere-lid-off  ->  anywhere.exe --lid off "<state dir>"
//
//   The original lid action is backed up to <state dir>\lid-backup.json on the
//   way in and restored (then deleted) on the way out.
//
// Deliberately PowerShell-free. Earlier versions shelled out to powershell.exe
// for both the elevation and the powercfg calls, which flashed a console window
// and broke outright wherever PowerShell is restricted (ExecutionPolicy/GPO,
// Constrained Language Mode, AV rules on "app launches PowerShell"). Elevation
// now goes through ShellExecuteEx("runas") on our own GUI executable — no
// console exists to show — and power settings are read/written through the
// Win32 power API instead of parsing localized `powercfg` output.
//
// Every step is logged to <state dir>\anywhere.log so a failure on a machine we
// cannot reach still says what actually went wrong.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use windows::core::{GUID, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HLOCAL, LocalFree, WAIT_TIMEOUT};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Power::{
    PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex, PowerSetActiveScheme,
    PowerWriteACValueIndex, PowerWriteDCValueIndex,
};
use windows::Win32::System::SystemServices::{GUID_LIDCLOSE_ACTION, GUID_SYSTEM_BUTTON_SUBGROUP};
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const TASK_ON: &str = "anywhere-lid-on";
const TASK_OFF: &str = "anywhere-lid-off";

/// Bumped whenever the shape of the installed tasks changes, so an upgrade
/// re-runs setup instead of driving tasks that point at the old helper.
/// v3: state moved to %USERPROFILE%\.anywhere\app and tasks now run a stable
/// copy of the exe (MSIX installs get a new path every version, and MSIX
/// virtualizes %LOCALAPPDATA% writes while the elevated task runs outside
/// the package context and would see different files).
const MARKER_VERSION: &str = "tasks-v3";

/// LIDACTION values: 0 = do nothing, 1 = sleep (the Windows default),
/// 2 = hibernate, 3 = shut down.
const LID_DO_NOTHING: u32 = 0;
const LID_SLEEP: u32 = 1;

/// Cancelled UAC prompt: HRESULT_FROM_WIN32(ERROR_CANCELLED).
const HRESULT_CANCELLED: i32 = -2147023673;

// ------------------------------------------------------------- plumbing ----

/// The elevated relaunches are told which folder to use instead of deriving it
/// again: an elevation may run as a different (administrator) account, whose
/// %LOCALAPPDATA% is a different profile entirely.
static STATE_OVERRIDE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// NOT %LOCALAPPDATA% — MSIX (Store) installs virtualize AppData writes
/// per-package, but the elevated tasks run outside the package context and
/// must see the exact same files. %USERPROFILE%\.anywhere is shared with the
/// CLI scripts; the app keeps its own `app` subfolder to avoid file clashes.
fn state_dir() -> PathBuf {
    if let Some(dir) = STATE_OVERRIDE.get() {
        return dir.clone();
    }
    let base = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join(".anywhere").join("app")
}

/// One-time migration from the pre-v0.1.3 location (%LOCALAPPDATA%\anywhere),
/// so an upgrade keeps the lid backup, log, and setup marker. Called once on
/// normal launch; a failed rename just means setup runs again.
pub fn migrate_state_dir() {
    let Ok(local) = std::env::var("LOCALAPPDATA") else {
        return;
    };
    let old = PathBuf::from(local).join("anywhere");
    let new = state_dir();
    if old.is_dir() && !new.exists() {
        if let Some(parent) = new.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::rename(&old, &new).is_ok() {
            log("migrated state from %LOCALAPPDATA%\\anywhere");
        }
    }
}

/// Where the Scheduled Tasks point: a stable copy of this exe that survives
/// app updates (MSIX install paths change every version). Mirrors the CLI's
/// `bin\anywhere.ps1` stable-copy design, with the same documented tradeoff:
/// the copy is user-writable, so the elevated tasks are not a security
/// boundary against same-user malware (see windows/README.md).
fn stable_exe() -> PathBuf {
    state_dir().join("bin").join("anywhere-helper.exe")
}

/// Keep the stable copy in sync with the running exe. Compares length +
/// mtime instead of hashing 10+ MB on every launch. A sharing violation
/// (an elevated task is running the copy right now) is left for next time.
fn sync_stable_exe() -> Result<PathBuf, String> {
    let cur = std::env::current_exe().map_err(|e| e.to_string())?;
    let dest = stable_exe();
    if cur == dest {
        return Ok(dest);
    }
    let needs_copy = match (std::fs::metadata(&cur), std::fs::metadata(&dest)) {
        (Ok(a), Ok(b)) => {
            a.len() != b.len()
                || match (a.modified(), b.modified()) {
                    (Ok(am), Ok(bm)) => am > bm,
                    _ => true,
                }
        }
        _ => true,
    };
    if needs_copy {
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::copy(&cur, &dest).map_err(|e| {
            log(&format!("stable-exe copy failed: {e}"));
            format!("ヘルパーの配置に失敗しました: {e}")
        })?;
        log("stable exe copy refreshed");
    }
    Ok(dest)
}

fn backup_file() -> PathBuf {
    state_dir().join("lid-backup.json")
}

fn log_file() -> PathBuf {
    state_dir().join("anywhere.log")
}

fn log(message: &str) {
    let _ = std::fs::create_dir_all(state_dir());
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_file())
    {
        use std::io::Write;
        let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let _ = writeln!(f, "[{stamp}] {message}");
    }
}

/// Errors the user might have to act on point at the log.
fn with_log_hint(message: &str) -> String {
    format!("{message}\n詳細: {}", log_file().display())
}

fn hidden(cmd: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut c = Command::new(cmd);
    c.creation_flags(CREATE_NO_WINDOW);
    c.stdin(Stdio::null());
    c.stdout(Stdio::null());
    c.stderr(Stdio::null());
    c
}

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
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

/// Relaunch ourselves elevated, hidden, and wait for the exit code.
/// A cancelled UAC prompt is reported as such rather than as a generic failure.
///
/// ShellExecuteEx may hand the request to a Shell extension, so it needs COM on
/// the calling thread — and we are called from a worker thread with neither COM
/// nor a message pump, hence the explicit CoInitializeEx and SEE_MASK_NOASYNC
/// (the documented combination for callers that are not a UI thread).
fn run_elevated(params: &str, timeout_ms: u32) -> Result<u32, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let file = wide(&exe.to_string_lossy());
    let verb = wide("runas");
    let args = wide(params);

    unsafe {
        // S_FALSE ("already initialized") counts as ours to undo; only
        // RPC_E_CHANGED_MODE means someone else owns the apartment.
        let owns_com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let result = (|| {
            let mut info = SHELLEXECUTEINFOW {
                cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
                lpVerb: PCWSTR(verb.as_ptr()),
                lpFile: PCWSTR(file.as_ptr()),
                lpParameters: PCWSTR(args.as_ptr()),
                nShow: SW_HIDE.0,
                ..Default::default()
            };
            if let Err(e) = ShellExecuteExW(&mut info) {
                log(&format!("ShellExecuteEx(runas) failed: {e}"));
                return Err(if e.code().0 == HRESULT_CANCELLED {
                    "管理者の許可がキャンセルされました".into()
                } else {
                    with_log_hint(&format!("管理者権限で起動できませんでした（{e}）"))
                });
            }
            if info.hProcess.is_invalid() {
                return Err(with_log_hint("管理者権限のプロセスを起動できませんでした"));
            }
            // On timeout GetExitCodeProcess would report STILL_ACTIVE (259)
            // as if it were an exit code — say what actually happened instead
            // (the elevated process is still running at this point).
            if WaitForSingleObject(info.hProcess, timeout_ms) == WAIT_TIMEOUT {
                let _ = CloseHandle(info.hProcess);
                log("run_elevated: timed out waiting for the elevated process");
                return Err(with_log_hint("管理者権限の処理が時間内に完了しませんでした"));
            }
            let mut code = 0u32;
            let _ = GetExitCodeProcess(info.hProcess, &mut code);
            let _ = CloseHandle(info.hProcess);
            Ok(code)
        })();
        if owns_com {
            CoUninitialize();
        }
        result
    }
}

// ------------------------------------------------------- power settings ----

/// GUID of the active power scheme. The API hands back a LocalAlloc'd copy.
fn active_scheme() -> Result<GUID, String> {
    unsafe {
        let mut ptr: *mut GUID = std::ptr::null_mut();
        let rc = PowerGetActiveScheme(None, &mut ptr);
        if rc.0 != 0 || ptr.is_null() {
            return Err(format!("PowerGetActiveScheme failed (rc={})", rc.0));
        }
        let guid = *ptr;
        let _ = LocalFree(Some(HLOCAL(ptr as *mut core::ffi::c_void)));
        Ok(guid)
    }
}

/// (AC, DC) lid-close action of the active scheme. None on machines that do
/// not expose the setting (desktops) or when the scheme cannot be read.
fn read_lid_action() -> Option<(u32, u32)> {
    let scheme = active_scheme().ok()?;
    unsafe {
        let (mut ac, mut dc) = (0u32, 0u32);
        let r1 = PowerReadACValueIndex(
            None,
            Some(&scheme),
            Some(&GUID_SYSTEM_BUTTON_SUBGROUP),
            Some(&GUID_LIDCLOSE_ACTION),
            &mut ac,
        );
        let r2 = PowerReadDCValueIndex(
            None,
            Some(&scheme),
            Some(&GUID_SYSTEM_BUTTON_SUBGROUP),
            Some(&GUID_LIDCLOSE_ACTION),
            &mut dc,
        );
        if r1.0 != 0 || r2 != 0 {
            return None;
        }
        Some((ac, dc))
    }
}

/// Write the lid-close action and re-activate the scheme so it takes effect.
/// Requires administrator rights — only ever called from the elevated helper.
fn write_lid_action(ac: u32, dc: u32) -> Result<(), String> {
    let scheme = active_scheme()?;
    unsafe {
        let r1 = PowerWriteACValueIndex(
            None,
            &scheme,
            Some(&GUID_SYSTEM_BUTTON_SUBGROUP),
            Some(&GUID_LIDCLOSE_ACTION),
            ac,
        );
        if r1.0 != 0 {
            return Err(format!("PowerWriteACValueIndex failed (rc={})", r1.0));
        }
        let r2 = PowerWriteDCValueIndex(
            None,
            &scheme,
            Some(&GUID_SYSTEM_BUTTON_SUBGROUP),
            Some(&GUID_LIDCLOSE_ACTION),
            dc,
        );
        if r2 != 0 {
            return Err(format!("PowerWriteDCValueIndex failed (rc={r2})"));
        }
        let r3 = PowerSetActiveScheme(None, Some(&scheme));
        if r3.0 != 0 {
            return Err(format!("PowerSetActiveScheme failed (rc={})", r3.0));
        }
    }
    Ok(())
}

// The backup keeps the JSON shape written by earlier versions, so an upgrade
// while the mode is ON can still restore the user's original setting.
fn save_backup(path: &Path, ac: u32, dc: u32) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(path, format!("{{\"ac\":{ac},\"dc\":{dc}}}")).map_err(|e| e.to_string())
}

fn load_backup(path: &Path) -> Option<(u32, u32)> {
    let text = std::fs::read_to_string(path).ok()?;
    Some((json_u32(&text, "ac")?, json_u32(&text, "dc")?))
}

/// Minimal reader for `"key": <number>` — enough for our own two-field file.
fn json_u32(text: &str, key: &str) -> Option<u32> {
    let at = text.find(&format!("\"{key}\""))?;
    let rest = &text[at + key.len() + 2..];
    let colon = rest.find(':')?;
    let digits: String = rest[colon + 1..]
        .chars()
        .skip_while(|c| c.is_whitespace())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

// -------------------------------------------------------- scheduled tasks --

fn task_exists(name: &str) -> bool {
    hidden("schtasks")
        .args(["/query", "/tn", name])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn run_task(name: &str) -> Result<(), String> {
    let out = hidden("schtasks")
        .args(["/run", "/tn", name])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("schtasks /run failed to start: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    Err(format!(
        "schtasks /run {name} exited with {:?}: {}",
        out.status.code(),
        console_text(&out.stdout, &out.stderr)
    ))
}

/// schtasks prints in the OEM code page; keep the ASCII skeleton (error codes,
/// task names) readable and drop the rest rather than logging mojibake.
fn console_text(stdout: &[u8], stderr: &[u8]) -> String {
    let mut text = String::new();
    for byte in stdout.iter().chain(stderr.iter()) {
        match byte {
            0x20..=0x7e => text.push(*byte as char),
            b'\n' | b'\r' | b'\t' => text.push(' '),
            _ => text.push('.'),
        }
    }
    let squeezed: Vec<&str> = text.split_whitespace().collect();
    squeezed.join(" ")
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Task Scheduler XML. Registered from XML rather than with plain `schtasks`
/// switches because two settings are load-bearing and only reachable this way:
/// the task must be allowed to start on battery (that is the entire use case)
/// and must not be stopped when the machine goes onto battery.
fn task_xml(user: &str, exe: &Path, mode: &str, dir: &Path) -> String {
    let description = if mode == "on" {
        "フタを閉じてもスリープしないように電源設定を変更します（anywhere）"
    } else {
        "フタを閉じたときの電源設定を元に戻します（anywhere）"
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>anywhere</Author>
    <Description>{description}</Description>
  </RegistrationInfo>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT2M</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>--lid {mode} "{dir}"</Arguments>
    </Exec>
  </Actions>
</Task>"#,
        user = xml_escape(user),
        exe = xml_escape(&exe.display().to_string()),
        dir = xml_escape(&dir.display().to_string()),
    )
}

/// schtasks only accepts UTF-16LE (with BOM) task XML.
fn write_utf16(path: &Path, text: &str) -> Result<(), String> {
    let mut bytes = vec![0xff, 0xfe];
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    std::fs::write(path, bytes).map_err(|e| e.to_string())
}

fn marker_file() -> PathBuf {
    state_dir().join("setup.txt")
}

/// The marker records which executable the installed tasks point at (the
/// stable copy), so a moved state dir or format change re-registers instead
/// of driving a dangling task.
fn marker_matches() -> bool {
    let Ok(text) = std::fs::read_to_string(marker_file()) else {
        return false;
    };
    let mut lines = text.lines();
    if lines.next() != Some(MARKER_VERSION) {
        return false;
    }
    let recorded = lines.next().unwrap_or_default();
    let expected = stable_exe().display().to_string();
    recorded.eq_ignore_ascii_case(&expected) && stable_exe().is_file()
}

// ------------------------------------------------------------- elevated ----

/// Runs elevated (from the UAC prompt at setup). Registers both tasks.
fn register_tasks(user: &str) -> Result<(), String> {
    let dir = state_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // Tasks target the stable copy, not this (elevated) process's own path —
    // MSIX install paths change every update. The non-elevated side already
    // synced the copy; doing it again here is a cheap no-op safeguard.
    let exe = sync_stable_exe()?;

    for (name, mode) in [(TASK_ON, "on"), (TASK_OFF, "off")] {
        let xml_path = dir.join(format!("{name}.xml"));
        write_utf16(&xml_path, &task_xml(user, &exe, mode, &dir))?;
        let out = hidden("schtasks")
            .args(["/create", "/tn", name, "/xml"])
            .arg(&xml_path)
            .arg("/f")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("schtasks を実行できませんでした: {e}"))?;
        let message = console_text(&out.stdout, &out.stderr);
        let _ = std::fs::remove_file(&xml_path);
        if !out.status.success() {
            log(&format!("register {name} FAILED: {message}"));
            return Err(format!("タスク {name} を登録できませんでした: {message}"));
        }
        log(&format!("register {name} ok: {message}"));
    }

    std::fs::write(
        marker_file(),
        format!("{MARKER_VERSION}\n{}\n", exe.display()),
    )
    .map_err(|e| e.to_string())?;

    // Leftovers from the PowerShell-based versions.
    let _ = std::fs::remove_file(dir.join("lidctl.ps1"));
    let _ = std::fs::remove_file(dir.join("setup-tasks.ps1"));
    Ok(())
}

/// What OFF should write back.
///
/// "Do nothing" is never a valid restore target, even when it is genuinely
/// what the user had before: OFF means "the lid puts the machine to sleep
/// again", so honouring it would make the button a no-op and leave the panel
/// stuck at ON forever. Same for a missing or unreadable backup.
fn restore_target(saved: Option<(u32, u32)>) -> (u32, u32) {
    match saved {
        Some(pair) if pair != (LID_DO_NOTHING, LID_DO_NOTHING) => pair,
        _ => (LID_SLEEP, LID_SLEEP),
    }
}

/// Runs elevated (from a scheduled task, or from a fallback UAC prompt).
fn apply_lid(mode: &str) -> Result<(), String> {
    let backup = backup_file();
    match mode {
        "on" => {
            // Back up once: a second "on" must not overwrite the real backup
            // with our own override. An unreadable current setting (some
            // machines hide LIDACTION) must not block the override either —
            // record the Windows default so OFF still has somewhere to return
            // to.
            if !backup.exists() {
                // Which branch this takes is the single most useful fact when
                // diagnosing a machine we cannot reach, so it is spelled out.
                let (ac, dc) = match read_lid_action() {
                    Some(pair) => {
                        log(&format!("ADMIN lid backup saved from the system (ac={} dc={})", pair.0, pair.1));
                        pair
                    }
                    None => {
                        log("ADMIN lid action is unreadable on this machine — backing up the Windows default (sleep)");
                        (LID_SLEEP, LID_SLEEP)
                    }
                };
                save_backup(&backup, ac, dc)?;
            }
            write_lid_action(LID_DO_NOTHING, LID_DO_NOTHING)?;
            log("ADMIN lid override applied");
        }
        "off" => {
            // A backup file means we own an override and OFF must undo it —
            // even if the file itself is unusable. Versions before this one
            // wrote `{"ac": null}` whenever they failed to read the current
            // setting, and honouring that literally would leave the machine
            // permanently awake with no way back from the UI.
            if backup.exists() {
                let (ac, dc) = restore_target(load_backup(&backup));
                write_lid_action(ac, dc)?;
                let _ = std::fs::remove_file(&backup);
                log(&format!("ADMIN lid setting restored (ac={ac} dc={dc})"));
            } else if read_lid_action() == Some((LID_DO_NOTHING, LID_DO_NOTHING)) {
                // No backup, yet the lid is still "do nothing" — it was lost
                // (crash, or an installer wiping the folder). Fall back to the
                // Windows default rather than leaving the user stuck.
                write_lid_action(LID_SLEEP, LID_SLEEP)?;
                log("ADMIN lid restore: no backup, reset to the default (sleep)");
            } else {
                // No backup and no override in place: nothing of ours to undo.
                log("ADMIN lid restore: nothing to do");
            }
        }
        other => return Err(format!("unknown lid mode: {other}")),
    }
    Ok(())
}

/// Non-UI runs of this executable:
///
///   --setup                          the panel's setup button, from a terminal
///   --register-tasks <user> <dir>     \ elevated by the two above / by the
///   --lid on|off <dir>                / registered tasks, never run by hand
///
/// Returns Some(exit code) when the process was launched for one of those and
/// must not start the UI, None for a normal launch.
pub fn handle_cli() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let verb = args.first()?.as_str();
    if !matches!(verb, "--lid" | "--register-tasks" | "--setup") {
        return None;
    }
    if verb == "--setup" {
        return Some(match run_setup() {
            Ok(()) => 0,
            Err(e) => {
                log(&format!("CLI setup FAILED: {e}"));
                3
            }
        });
    }
    // Third argument (both verbs): the calling app's state folder.
    if let Some(dir) = args.get(2) {
        let _ = STATE_OVERRIDE.set(PathBuf::from(dir));
    }
    let subject = args.get(1).cloned().unwrap_or_default();

    Some(match verb {
        "--lid" => match apply_lid(&subject) {
            Ok(()) => 0,
            Err(e) => {
                log(&format!("ADMIN lid {subject} FAILED: {e}"));
                1
            }
        },
        _ => match register_tasks(&subject) {
            Ok(()) => 0,
            Err(e) => {
                log(&format!("ADMIN register-tasks FAILED: {e}"));
                2
            }
        },
    })
}

// ------------------------------------------------------------------ API ----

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

/// Tasks do not disappear behind our back, so the positive answer is cached —
/// this is polled every few seconds and each check costs two processes.
static SETUP_OK: AtomicBool = AtomicBool::new(false);

pub fn setup_done() -> bool {
    if SETUP_OK.load(Ordering::Relaxed) {
        return true;
    }
    let ok = marker_matches() && task_exists(TASK_ON) && task_exists(TASK_OFF);
    if ok {
        SETUP_OK.store(true, Ordering::Relaxed);
    }
    ok
}

pub fn run_setup() -> Result<(), String> {
    let dir = state_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    // Place the stable copy while still running as the plain user, so the
    // file is owned by them and the elevated side only has to verify it.
    sync_stable_exe()?;

    // The elevated process may run as a different (admin) account, so both the
    // account the tasks belong to and the folder they read/write are passed in
    // explicitly instead of being re-derived over there.
    let domain = std::env::var("USERDOMAIN")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_default();
    let name = std::env::var("USERNAME").unwrap_or_default();
    let user = if domain.is_empty() {
        name
    } else {
        format!("{domain}\\{name}")
    };
    // The name is embedded in a quoted command line (and in task XML, which
    // is escaped separately). Windows forbids `"` in account names, so one
    // here means the environment is lying — refuse rather than mis-parse.
    if user.contains('"') {
        return Err("ユーザー名に使用できない文字が含まれています".into());
    }
    log(&format!("setup: registering tasks for {user}"));

    let params = format!("--register-tasks \"{user}\" \"{}\"", dir.display());
    let code = run_elevated(&params, 180_000)?;
    if code != 0 {
        return Err(with_log_hint(&format!(
            "セットアップを完了できませんでした（コード {code}）"
        )));
    }

    SETUP_OK.store(false, Ordering::Relaxed);
    if setup_done() {
        log("setup: done");
        Ok(())
    } else {
        Err(with_log_hint("セットアップの確認に失敗しました"))
    }
}

/// Ask the elevated helper to change the lid action, preferring the registered
/// task (silent) and falling back to a UAC prompt if the task cannot deliver.
fn drive_lid(mode: &str, task: &str, done: impl Fn() -> bool + Copy) -> Result<(), String> {
    match run_task(task) {
        Ok(()) => {
            if wait_for(done, 10_000) {
                return Ok(());
            }
            log(&format!("{task}: ran but the setting did not change"));
        }
        Err(e) => log(&format!("{task}: {e}")),
    }

    // The task path can fail on machines where task registration went stale or
    // is locked down. Falling back to a direct elevation costs a UAC prompt —
    // exactly what the task exists to avoid — but keeps the app working.
    log(&format!("falling back to direct elevation for lid {mode}"));
    let code = run_elevated(&format!("--lid {mode} \"{}\"", state_dir().display()), 120_000)?;
    if code == 0 && wait_for(done, 5_000) {
        Ok(())
    } else {
        Err(with_log_hint(&format!(
            "フタを閉じたときの設定を変更できませんでした（コード {code}）"
        )))
    }
}

pub fn lid_disable() -> Result<(), String> {
    drive_lid("on", TASK_ON, || lid_disabled() == Some(true))
}

pub fn lid_restore() -> Result<(), String> {
    // The system, not our own bookkeeping, decides whether there is anything
    // to undo: a stale backup or a lost one must never leave the user without
    // a way back to normal sleep.
    if !backup_file().exists() && lid_disabled() != Some(true) {
        return Ok(());
    }
    drive_lid("off", TASK_OFF, || {
        !backup_file().exists() && lid_disabled() != Some(true)
    })
}

pub fn lid_disabled() -> Option<bool> {
    match read_lid_action() {
        Some((ac, dc)) => Some(ac == LID_DO_NOTHING && dc == LID_DO_NOTHING),
        // The scheme cannot be read (no lid on this machine, locked-down power
        // policy...). A backup on disk means we did apply the override, so say
        // ON — reporting OFF would hide the only control that turns it off.
        None => backup_file().exists().then_some(true),
    }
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

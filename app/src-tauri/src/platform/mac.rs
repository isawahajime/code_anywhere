// macOS implementation.
//
// - Idle sleep: spawn `caffeinate -dimu -w <our pid>`; the -w flag makes the
//   child exit automatically if this app dies, so nothing leaks.
// - Lid-close sleep: `sudo -n pmset -a disablesleep 1|0`, made passwordless by
//   a tightly-scoped sudoers rule installed once via an admin prompt.
//   The rule is shared with the anywhere CLI (`/etc/sudoers.d/anywhere`).
//   Unlike caffeinate, this setting is persistent: it survives a crash or a
//   force-quit of this app, so main.rs keeps an on-disk marker to undo it
//   on the next launch.
// - After restoring, a lid that is already closed is not re-evaluated by
//   powerd (observed on this hardware, not documented by Apple), so the
//   caller forces sleep with `pmset sleepnow` when appropriate.

use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

const PMSET: &str = "/usr/bin/pmset";
const SUDO: &str = "/usr/bin/sudo";

pub struct KeepAwake(std::process::Child);

impl KeepAwake {
    pub fn start() -> Result<Self, String> {
        let pid = std::process::id().to_string();
        Command::new("/usr/bin/caffeinate")
            .args(["-dimu", "-w", &pid])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(KeepAwake)
            .map_err(|e| format!("caffeinate を起動できませんでした: {e}"))
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The sudoers rule does not disappear behind our back, so the positive
/// answer is cached — this is polled every few seconds by the UI and each
/// check costs a sudo subprocess. (Mirrors SETUP_OK on the Windows side.)
static SETUP_OK: AtomicBool = AtomicBool::new(false);

pub fn setup_done() -> bool {
    if SETUP_OK.load(Ordering::Relaxed) {
        return true;
    }
    // `sudo -n -l <cmd>` exits 0 when the command is allowed without a password.
    let ok = Command::new(SUDO)
        .args(["-n", "-l", PMSET, "-a", "disablesleep", "1"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        SETUP_OK.store(true, Ordering::Relaxed);
    }
    ok
}

pub fn run_setup() -> Result<(), String> {
    if setup_done() {
        return Ok(());
    }
    let user =
        std::env::var("USER").map_err(|_| "ユーザー名を取得できませんでした".to_string())?;
    // The username is written into a sudoers file: refuse anything unusual.
    if user.is_empty()
        || !user
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err("ユーザー名に使用できない文字が含まれています".into());
    }

    let script = format!(
        r#"#!/bin/sh
set -e
TMP=$(/usr/bin/mktemp)
/bin/cat > "$TMP" <<'SUDOERS'
# Installed by the anywhere desktop app
{user} ALL=(root) NOPASSWD: /usr/bin/pmset -a disablesleep 0, /usr/bin/pmset -a disablesleep 1
SUDOERS
/usr/sbin/visudo -c -f "$TMP" >/dev/null
/usr/bin/install -m 0440 -o root -g wheel "$TMP" /etc/sudoers.d/anywhere
/bin/rm -f "$TMP"
"#
    );

    // Embed the script directly in the `do shell script` line instead of
    // writing it to a temp file: a file at a predictable path could be
    // swapped by another process between our write and the user approving
    // the admin prompt (TOCTOU), piggybacking code into the root execution.
    let escaped = script
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n");
    let osa = format!(
        "do shell script (\"/bin/sh -c \" & quoted form of \"{escaped}\") \
         with administrator privileges \
         with prompt \"anywhere がスリープ設定を切り替えるための権限を設定します。\""
    );
    let out = Command::new("/usr/bin/osascript")
        .args(["-e", &osa])
        .output()
        .map_err(|e| e.to_string())?;

    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        if err.contains("-128") {
            return Err("キャンセルされました".into());
        }
        return Err(format!("セットアップに失敗しました: {}", err.trim()));
    }
    if setup_done() {
        Ok(())
    } else {
        Err("セットアップの確認に失敗しました".into())
    }
}

fn pmset_disablesleep(value: u8) -> Result<(), String> {
    let ok = Command::new(SUDO)
        .args(["-n", PMSET, "-a", "disablesleep", &value.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        Ok(())
    } else {
        Err("スリープ設定を変更できませんでした。セットアップをやり直してください".into())
    }
}

pub fn lid_disable() -> Result<(), String> {
    pmset_disablesleep(1)
}

pub fn lid_restore() -> Result<(), String> {
    pmset_disablesleep(0)
}

pub fn lid_disabled() -> Option<bool> {
    let out = Command::new(PMSET).arg("-g").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if line.contains("SleepDisabled") {
            return Some(line.trim().ends_with('1'));
        }
    }
    None
}

pub fn power_info() -> (String, Option<u8>) {
    let Ok(out) = Command::new(PMSET).args(["-g", "batt"]).output() else {
        return ("不明".into(), None);
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let source = if text.contains("AC Power") {
        "AC電源"
    } else {
        "バッテリー"
    };
    let percent = text
        .split(|c: char| c.is_whitespace() || c == ';')
        .find_map(|tok| tok.strip_suffix('%').and_then(|n| n.parse::<u8>().ok()));
    (source.to_string(), percent)
}

/// True when the built-in display's lid is closed (IOPMrootDomain's
/// AppleClamshellState). False when it cannot be determined.
pub fn lid_closed() -> bool {
    let Ok(out) = Command::new("/usr/sbin/ioreg")
        .args(["-r", "-k", "AppleClamshellState", "-d", "1"])
        .output()
    else {
        return false;
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .any(|l| l.contains("\"AppleClamshellState\" = Yes"))
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGGetOnlineDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayIsBuiltin(display: u32) -> u32;
}

/// True when a non-built-in display is connected.
fn external_display_online() -> bool {
    let mut ids = [0u32; 16];
    let mut count = 0u32;
    // SAFETY: the buffer holds `ids.len()` entries and CoreGraphics writes at
    // most that many, reporting the number written in `count`.
    let err = unsafe { CGGetOnlineDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    if err != 0 {
        return false;
    }
    ids[..(count as usize).min(ids.len())]
        .iter()
        .any(|&id| unsafe { CGDisplayIsBuiltin(id) } == 0)
}

/// Should the machine be put to sleep now that the lid override is gone?
/// Yes when the lid is closed, unless it is running in the supported
/// clamshell setup (external display + AC power), where macOS itself keeps
/// it awake on purpose.
pub fn should_sleep_after_restore() -> bool {
    if !lid_closed() {
        return false;
    }
    let on_ac = power_info().0 == "AC電源";
    !(on_ac && external_display_online())
}

/// Immediate system sleep (`pmset sleepnow`). Needs no sudoers entry.
pub fn sleep_now() -> Result<(), String> {
    let ok = Command::new(PMSET)
        .arg("sleepnow")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        Ok(())
    } else {
        Err("スリープに移行できませんでした".into())
    }
}

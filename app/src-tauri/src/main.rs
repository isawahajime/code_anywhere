// anywhere desktop app - keep your laptop working with the lid closed.
//
// A single small window + a tray/menu-bar icon. All power-state logic lives
// in `platform::{mac,win}`; this file wires state, commands, tray, and the
// auto-off timer together.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod platform;

use serde::Serialize;
use std::sync::Mutex;
use tauri::{
    image::Image,
    menu::{Menu, MenuBuilder, MenuItemBuilder, SubmenuBuilder},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, Wry,
};

const TRAY_ID: &str = "anywhere-tray";

const TRAY_ON_PNG: &[u8] = include_bytes!("../icons/tray-on.png");
#[cfg(target_os = "macos")]
const TRAY_OFF_PNG: &[u8] = include_bytes!("../icons/tray-template.png");
#[cfg(not(target_os = "macos"))]
const TRAY_OFF_PNG: &[u8] = include_bytes!("../icons/tray-off.png");

struct AppState {
    keepawake: Option<platform::KeepAwake>,
    timer: Option<TimerHandle>,
    fresh_install: bool,
    /// This app applied the lid override and has not restored it yet.
    /// Tracked separately from `keepawake`: the override is persistent
    /// system state and must be undone even if the keep-awake is gone.
    lid_owned: bool,
    /// Battery percentage below which an ON session (on battery) is turned
    /// OFF and the machine put to sleep. 0 = disabled.
    battery_threshold: u8,
    /// app_data_dir, for the lid marker and the threshold setting.
    data_dir: Option<std::path::PathBuf>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            keepawake: None,
            timer: None,
            fresh_install: false,
            lid_owned: false,
            battery_threshold: DEFAULT_BATTERY_THRESHOLD,
            data_dir: None,
        }
    }
}

/// Serializes whole ON/OFF transitions (tray, panel, timer, battery guard),
/// so concurrent requests cannot interleave between the privileged pmset
/// call and the state update.
#[derive(Default)]
struct OpLock(tauri::async_runtime::Mutex<()>);

const DEFAULT_BATTERY_THRESHOLD: u8 = 20;
const MAX_BATTERY_THRESHOLD: u8 = 50;
const BATTERY_CHECK_SECS: u64 = 30;
const LID_MARKER: &str = "lid-owned";
const THRESHOLD_FILE: &str = "battery-threshold";

/// What to do after the lid override is restored.
#[derive(Clone, Copy, PartialEq)]
enum AfterOff {
    /// Sleep only if the lid is closed (and not in clamshell mode).
    SleepIfLidClosed,
    /// Sleep unconditionally (battery guard).
    Sleep,
}

struct TimerHandle {
    end_ts: i64,
    task: tauri::async_runtime::JoinHandle<()>,
}

#[derive(Serialize, Clone)]
struct Status {
    on: bool,
    setup_done: bool,
    power_source: String,
    battery_percent: Option<u8>,
    timer_end: Option<i64>,
    fresh_install: bool,
    battery_threshold: u8,
}

/// Identity of the installed binary — changes whenever the app is
/// (re)installed or updated, so the tutorial can replay on a fresh install.
fn install_stamp() -> String {
    let exe = std::env::current_exe().unwrap_or_default();
    let mut parts = vec![exe.display().to_string()];
    if let Ok(meta) = std::fs::metadata(&exe) {
        parts.push(meta.len().to_string());
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            parts.push(meta.ino().to_string());
        }
        if let Ok(created) = meta.created() {
            if let Ok(d) = created.duration_since(std::time::UNIX_EPOCH) {
                parts.push(d.as_secs().to_string());
            }
        }
    }
    parts.join("|")
}

/// True on the first launch after an install/update. Stamps immediately,
/// so the flag holds for this process run only.
fn check_fresh_install(app: &AppHandle) -> bool {
    let Ok(dir) = app.path().app_data_dir() else {
        return false;
    };
    let _ = std::fs::create_dir_all(&dir);
    let stamp_path = dir.join("install-stamp");
    let current = install_stamp();
    let stored = std::fs::read_to_string(&stamp_path).unwrap_or_default();
    let fresh = stored != current;
    if fresh {
        let _ = std::fs::write(&stamp_path, &current);
    }
    fresh
}

fn now_ts() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Lock the shared state, recovering from poisoning: a panic on another
/// thread must not wedge the tray app (the state is a couple of Options,
/// valid regardless of where a holder panicked).
fn lock_state(app: &AppHandle) -> std::sync::MutexGuard<'_, AppState> {
    app.state::<Mutex<AppState>>()
        .inner()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn read_status(app: &AppHandle) -> Status {
    let guard = lock_state(app);
    let (power_source, battery_percent) = platform::power_info();
    Status {
        on: platform::lid_disabled().unwrap_or(guard.keepawake.is_some()),
        setup_done: platform::setup_done(),
        power_source,
        battery_percent,
        timer_end: guard.timer.as_ref().map(|t| t.end_ts),
        fresh_install: guard.fresh_install,
        battery_threshold: guard.battery_threshold,
    }
}

fn data_file(app: &AppHandle, name: &str) -> Option<std::path::PathBuf> {
    lock_state(app).data_dir.as_ref().map(|d| d.join(name))
}

/// Record that the lid override is (about to be) ours. Written before the
/// pmset call, so a crash at any point leaves the marker behind and the next
/// launch restores the system.
fn write_lid_marker(app: &AppHandle) {
    if let Some(path) = data_file(app, LID_MARKER) {
        let _ = std::fs::write(path, format!("{} {}", now_ts(), std::process::id()));
    }
}

fn remove_lid_marker(app: &AppHandle) {
    if let Some(path) = data_file(app, LID_MARKER) {
        let _ = std::fs::remove_file(path);
    }
}

fn load_battery_threshold(dir: &std::path::Path) -> u8 {
    std::fs::read_to_string(dir.join(THRESHOLD_FILE))
        .ok()
        .and_then(|s| s.trim().parse::<u8>().ok())
        .map(|v| v.min(MAX_BATTERY_THRESHOLD))
        .unwrap_or(DEFAULT_BATTERY_THRESHOLD)
}

/// Restore the lid override, retrying a few times: a failure here leaves the
/// machine unable to sleep. Success is confirmed against the system state.
fn restore_lid_with_retry() -> Result<(), String> {
    // Windows' lid_restore already waits for and verifies its elevated task;
    // repeating it would only multiply that wait.
    const ATTEMPTS: u32 = if cfg!(target_os = "macos") { 3 } else { 1 };
    let mut attempt = 0;
    loop {
        let result = platform::lid_restore();
        if result.is_ok() && platform::lid_disabled() != Some(true) {
            return Ok(());
        }
        attempt += 1;
        if attempt >= ATTEMPTS {
            return result.and(Err(
                "スリープ設定を元に戻せませんでした。もう一度 OFF にしてください".into(),
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

/// After the lid override is gone, put the machine to sleep if `after` asks
/// for it. macOS only: a lid that closed while the override was active is
/// not re-evaluated when it is lifted, so without this the machine would
/// stay awake (on battery, until it runs flat).
#[cfg(target_os = "macos")]
fn sleep_after_off(after: AfterOff) -> Result<(), String> {
    if after == AfterOff::Sleep || platform::should_sleep_after_restore() {
        platform::sleep_now()
    } else {
        Ok(())
    }
}

#[cfg(not(target_os = "macos"))]
fn sleep_after_off(_after: AfterOff) -> Result<(), String> {
    Ok(())
}

fn cancel_timer(app: &AppHandle) {
    if let Some(t) = lock_state(app).timer.take() {
        t.task.abort();
    }
}

/// Refresh tray + notify the frontend, returning the fresh status.
fn finish_update(app: &AppHandle) -> Result<Status, String> {
    let st = read_status(app);
    update_tray(app, &st);
    let _ = app.emit("status-changed", st.clone());
    Ok(st)
}

async fn do_turn_on(app: AppHandle, duration_secs: Option<u64>) -> Result<Status, String> {
    if !platform::setup_done() {
        return Err("setup_required".into());
    }
    let ops = app.state::<OpLock>();
    let _op = ops.0.lock().await;

    // A new ON always supersedes any pending auto-off timer.
    cancel_timer(&app);

    let was_owned = lock_state(&app).lid_owned;
    write_lid_marker(&app);
    let applied = tauri::async_runtime::spawn_blocking(platform::lid_disable)
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
    if let Err(e) = applied {
        if !was_owned {
            remove_lid_marker(&app);
        }
        return Err(e);
    }

    let started = {
        let mut guard = lock_state(&app);
        guard.lid_owned = true;
        if guard.keepawake.is_none() {
            platform::KeepAwake::start().map(|k| guard.keepawake = Some(k))
        } else {
            Ok(())
        }
    };
    if let Err(e) = started {
        // Do not leave the lid override behind without the rest of ON.
        let restored = tauri::async_runtime::spawn_blocking(restore_lid_with_retry)
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);
        if restored.is_ok() {
            lock_state(&app).lid_owned = false;
            remove_lid_marker(&app);
        }
        let _ = finish_update(&app);
        return Err(e);
    }

    if let Some(secs) = duration_secs.filter(|s| *s > 0) {
        let end_ts = now_ts() + secs as i64;
        let app2 = app.clone();
        let task = tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
            let ops = app2.state::<OpLock>();
            let _op = ops.0.lock().await;
            // Detach ourselves first so turn_off doesn't abort this task in
            // the middle of the restore — but only if the stored handle is
            // still ours; a concurrent ON may have installed a newer timer.
            {
                let mut guard = lock_state(&app2);
                if guard.timer.as_ref().map(|t| t.end_ts) != Some(end_ts) {
                    return;
                }
                guard.timer = None;
            }
            if let Err(e) = turn_off_locked(&app2, AfterOff::SleepIfLidClosed).await {
                // Surface failures in the panel rather than failing silently.
                show_main_window(&app2);
                let _ = app2.emit("action-failed", Some(e));
            }
        });
        // Abort any timer racing with this one — dropping a handle without
        // aborting would leave its task alive to fire an unexpected OFF.
        if let Some(old) = lock_state(&app).timer.replace(TimerHandle { end_ts, task }) {
            old.task.abort();
        }
    }

    finish_update(&app)
}

async fn do_turn_off(app: AppHandle) -> Result<Status, String> {
    let ops = app.state::<OpLock>();
    let _op = ops.0.lock().await;
    turn_off_locked(&app, AfterOff::SleepIfLidClosed).await
}

/// The common OFF path (panel, tray, timer, battery guard). Caller holds
/// the OpLock.
async fn turn_off_locked(app: &AppHandle, after: AfterOff) -> Result<Status, String> {
    cancel_timer(app);
    lock_state(app).keepawake.take(); // Drop kills the keep-awake.
    let restore = tauri::async_runtime::spawn_blocking(restore_lid_with_retry)
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
    if restore.is_ok() {
        lock_state(app).lid_owned = false;
        remove_lid_marker(app);
    }
    let st = finish_update(app)?;
    // Surface a restore failure after the UI state is refreshed. Sleep only
    // once the override is really gone (sleepnow would not take effect while
    // SleepDisabled is set anyway).
    restore?;
    tauri::async_runtime::spawn_blocking(move || sleep_after_off(after))
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r)?;
    Ok(st)
}

/// While this app holds the lid override, turn it OFF and sleep once the
/// battery drops below the configured threshold. Runs in Rust so it works
/// with the panel hidden and the lid closed.
async fn battery_guard(app: AppHandle) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(BATTERY_CHECK_SECS));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let threshold = {
            let guard = lock_state(&app);
            if !guard.lid_owned || guard.battery_threshold == 0 {
                continue;
            }
            guard.battery_threshold
        };
        let Ok((source, Some(pct))) =
            tauri::async_runtime::spawn_blocking(platform::power_info).await
        else {
            continue;
        };
        if source != "バッテリー" || pct >= threshold {
            continue;
        }
        let ops = app.state::<OpLock>();
        let _op = ops.0.lock().await;
        if !lock_state(&app).lid_owned {
            continue; // turned OFF while we waited for the lock
        }
        let msg = format!("バッテリー残量が {pct}% になったため、OFF にしてスリープします");
        notify(&msg);
        let _ = app.emit("notice", msg);
        if let Err(e) = turn_off_locked(&app, AfterOff::Sleep).await {
            show_main_window(&app);
            let _ = app.emit("action-failed", Some(e));
        }
    }
}

/// Best-effort system notification (the panel may be hidden or the lid shut).
fn notify(message: &str) {
    #[cfg(target_os = "macos")]
    {
        let escaped = message.replace('\\', "\\\\").replace('"', "\\\"");
        let _ = std::process::Command::new("/usr/bin/osascript")
            .args([
                "-e",
                &format!("display notification \"{escaped}\" with title \"anywhere\""),
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(not(target_os = "macos"))]
    let _ = message;
}

// ------------------------------------------------------------ commands ----

#[tauri::command]
async fn status(app: AppHandle) -> Status {
    read_status(&app)
}

#[tauri::command]
async fn setup(app: AppHandle) -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(platform::run_setup)
        .await
        .map_err(|e| e.to_string())??;
    finish_update(&app)
}

#[tauri::command]
async fn turn_on(app: AppHandle, duration_secs: Option<u64>) -> Result<Status, String> {
    do_turn_on(app, duration_secs).await
}

#[tauri::command]
async fn turn_off(app: AppHandle) -> Result<Status, String> {
    do_turn_off(app).await
}

#[tauri::command]
async fn set_battery_threshold(app: AppHandle, percent: u8) -> Result<Status, String> {
    let percent = percent.min(MAX_BATTERY_THRESHOLD);
    lock_state(&app).battery_threshold = percent;
    if let Some(path) = data_file(&app, THRESHOLD_FILE) {
        std::fs::write(path, percent.to_string())
            .map_err(|e| format!("設定を保存できませんでした: {e}"))?;
    }
    finish_update(&app)
}

// ---------------------------------------------------------------- tray ----

fn fmt_clock(ts: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|t| t.format("%H:%M").to_string())
        .unwrap_or_default()
}

fn build_tray_menu(app: &AppHandle, st: &Status) -> tauri::Result<Menu<Wry>> {
    let status_text = if st.on {
        match st.timer_end {
            Some(end) => format!("ON - {} に自動OFF", fmt_clock(end)),
            None => "ON - フタを閉じても動作中".to_string(),
        }
    } else {
        "OFF - 通常のスリープ設定".to_string()
    };
    let status_item = MenuItemBuilder::with_id("noop", status_text)
        .enabled(false)
        .build(app)?;
    let open = MenuItemBuilder::with_id("open", "パネルを開く").build(app)?;
    let tutorial = MenuItemBuilder::with_id("tutorial", "チュートリアルを見る").build(app)?;
    let quit = MenuItemBuilder::with_id("quit", "終了").build(app)?;

    let mut menu = MenuBuilder::new(app).item(&status_item).separator();
    if st.on {
        let off = MenuItemBuilder::with_id("off", "OFFにする").build(app)?;
        menu = menu.item(&off);
    } else {
        let on = MenuItemBuilder::with_id("on", "ONにする").build(app)?;
        let timed = SubmenuBuilder::new(app, "時間を決めてON")
            .item(&MenuItemBuilder::with_id("on30", "30分").build(app)?)
            .item(&MenuItemBuilder::with_id("on60", "1時間").build(app)?)
            .item(&MenuItemBuilder::with_id("on120", "2時間").build(app)?)
            .item(&MenuItemBuilder::with_id("on240", "4時間").build(app)?)
            .build()?;
        menu = menu.item(&on).item(&timed);
    }
    menu.separator()
        .item(&open)
        .item(&tutorial)
        .separator()
        .item(&quit)
        .build()
}

fn update_tray(app: &AppHandle, st: &Status) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    if let Ok(menu) = build_tray_menu(app, st) {
        let _ = tray.set_menu(Some(menu));
    }
    let bytes: &[u8] = if st.on { TRAY_ON_PNG } else { TRAY_OFF_PNG };
    if let Ok(img) = Image::from_bytes(bytes) {
        let _ = tray.set_icon(Some(img));
        #[cfg(target_os = "macos")]
        let _ = tray.set_icon_as_template(!st.on);
    }
    let tooltip = if st.on { "anywhere: ON" } else { "anywhere: OFF" };
    let _ = tray.set_tooltip(Some(tooltip));
}

fn show_main_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn spawn_menu_action(app: &AppHandle, id: &str) {
    let app = app.clone();
    let duration = match id {
        "on30" => Some(30 * 60),
        "on60" => Some(60 * 60),
        "on120" => Some(120 * 60),
        "on240" => Some(240 * 60),
        _ => None,
    };
    let turn_on = id.starts_with("on");
    tauri::async_runtime::spawn(async move {
        let result = if turn_on {
            do_turn_on(app.clone(), duration).await
        } else {
            do_turn_off(app.clone()).await
        };
        if result.is_err() {
            // Surface failures in the panel rather than failing silently.
            show_main_window(&app);
            let _ = app.emit("action-failed", result.err());
        }
    });
}

/// Synchronous OFF on the way out. `allow_sleep` is false for RunEvent::Exit,
/// which also fires on logout/shutdown, where forcing sleep would get in the
/// way of the shutdown itself.
fn cleanup(app: &AppHandle, allow_sleep: bool) {
    // Restore the system only if this app enabled the mode.
    let we_enabled = {
        let mut guard = lock_state(app);
        if let Some(t) = guard.timer.take() {
            t.task.abort();
        }
        let had_keepawake = guard.keepawake.take().is_some();
        had_keepawake || guard.lid_owned
    };
    if we_enabled && restore_lid_with_retry().is_ok() {
        lock_state(app).lid_owned = false;
        remove_lid_marker(app);
        if allow_sleep {
            let _ = sleep_after_off(AfterOff::SleepIfLidClosed);
        }
    }
}

/// A marker left by a previous run means it ended (crash, force-quit, power
/// loss) without undoing the lid override: undo it now. Without a marker an
/// active override was set by someone else (e.g. the CLI) and is left alone.
fn recover_stale_override(app: &AppHandle) {
    let Some(marker) = data_file(app, LID_MARKER) else {
        return;
    };
    if !marker.exists() {
        return;
    }
    if platform::lid_disabled() == Some(true) {
        if restore_lid_with_retry().is_err() {
            // Keep the marker and treat the override as ours, so OFF / quit
            // and the next launch try again.
            lock_state(app).lid_owned = true;
            return;
        }
        let _ = sleep_after_off(AfterOff::SleepIfLidClosed);
    }
    let _ = std::fs::remove_file(marker);
}

/// macOS: when launched from outside /Applications (typically straight from
/// the DMG), offer to install and relaunch — one double-click becomes
/// "installed, running, tutorial playing". The classic move-to-Applications
/// pattern; auto-run from a DMG itself is not allowed by macOS.
#[cfg(target_os = "macos")]
fn offer_install_to_applications() {
    use std::process::Command;

    if std::env::var("ANYWHERE_NO_INSTALL").is_ok() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    // .app bundle root = exe/../../.. ; absent in dev runs.
    let Some(bundle) = exe.ancestors().nth(3).map(|p| p.to_path_buf()) else {
        return;
    };
    if bundle.extension().map_or(true, |e| e != "app") {
        return;
    }
    if bundle.to_string_lossy().starts_with("/Applications/") {
        return;
    }

    let script = r#"display dialog "anywhere をアプリケーションフォルダにインストールして起動します。" buttons {"このまま使う", "インストールして起動"} default button "インストールして起動" with title "anywhere のインストール""#;
    let Ok(out) = Command::new("/usr/bin/osascript").args(["-e", script]).output() else {
        return;
    };
    if !String::from_utf8_lossy(&out.stdout).contains("インストールして起動") {
        return; // declined or cancelled: keep running from here
    }

    let dest = "/Applications/anywhere.app";
    // Ask any running copy to quit so the bundle can be replaced safely
    // (it restores the power settings on the way out).
    // Long enough for that copy's Exit handler to restore power settings.
    const QUIT_GRACE: std::time::Duration = std::time::Duration::from_millis(800);
    let _ = Command::new("/usr/bin/osascript")
        .args(["-e", r#"tell application "anywhere" to quit"#])
        .status();
    std::thread::sleep(QUIT_GRACE);

    let _ = Command::new("/bin/rm").args(["-rf", dest]).status();
    let copied = Command::new("/usr/bin/ditto")
        .arg(&bundle)
        .arg(dest)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if copied {
        // Launch Services refuses to start a second instance of the same
        // bundle id while we are still alive — so detach a tiny watcher that
        // waits for THIS process to exit, then opens the installed copy.
        // If we were launched from the DMG, eject it too: the installer
        // window disappears by itself once the app is running.
        let eject_cmd = bundle
            .parent()
            .filter(|p| p.to_string_lossy().starts_with("/Volumes/"))
            .map(|p| {
                // Escape ' so a volume name containing one can't break out of
                // the single-quoted sh string.
                let vol = p.display().to_string().replace('\'', r"'\''");
                format!("; /bin/sleep 1; /usr/bin/hdiutil detach '{vol}' -quiet || true")
            })
            .unwrap_or_default();
        let relauncher = format!(
            "while /bin/kill -0 {pid} 2>/dev/null; do /bin/sleep 0.2; done; /usr/bin/open '{dest}'{eject_cmd}",
            pid = std::process::id()
        );
        let _ = Command::new("/bin/sh").args(["-c", &relauncher]).spawn();
        std::process::exit(0);
    }
    // Copy failed: fall through and run from the current location.
}

fn main() {
    // Windows runs its privileged work by relaunching this same executable
    // elevated (`--lid on|off`, `--register-tasks`). Those runs do the job and
    // exit before any UI exists.
    #[cfg(windows)]
    if let Some(code) = platform::handle_cli() {
        std::process::exit(code);
    }
    // Pick up state from pre-v0.1.3 installs (%LOCALAPPDATA%\anywhere).
    #[cfg(windows)]
    platform::migrate_state_dir();

    #[cfg(target_os = "macos")]
    offer_install_to_applications();

    tauri::Builder::default()
        // A second launch (e.g. from the DMG) just raises the existing panel.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }))
        .manage(Mutex::new(AppState::default()))
        .manage(OpLock::default())
        .invoke_handler(tauri::generate_handler![
            status,
            setup,
            turn_on,
            turn_off,
            set_battery_threshold
        ])
        .setup(|app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            // Accessory apps don't activate on launch; bring the panel to
            // the front so the first-run tutorial is actually seen.
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.show();
                let _ = w.set_focus();
            }

            let handle = app.handle().clone();
            let fresh = check_fresh_install(&handle);
            {
                let mut guard = lock_state(&handle);
                guard.fresh_install = fresh;
                if let Ok(dir) = handle.path().app_data_dir() {
                    let _ = std::fs::create_dir_all(&dir);
                    guard.battery_threshold = load_battery_threshold(&dir);
                    guard.data_dir = Some(dir);
                }
            }
            // The lid override outlives this process. Undo one left behind by
            // a previous run of ours; one set by someone else is shown as ON
            // (the panel's OFF still restores it) but not adopted.
            recover_stale_override(&handle);
            let st = read_status(&handle);
            tauri::async_runtime::spawn(battery_guard(handle.clone()));
            let menu = build_tray_menu(&handle, &st)?;
            let icon_bytes: &[u8] = if st.on { TRAY_ON_PNG } else { TRAY_OFF_PNG };
            let tray = TrayIconBuilder::with_id(TRAY_ID)
                .icon(Image::from_bytes(icon_bytes)?)
                .menu(&menu)
                .tooltip("anywhere")
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => show_main_window(app),
                    "tutorial" => {
                        show_main_window(app);
                        let _ = app.emit("show-onboarding", ());
                    }
                    "quit" => {
                        cleanup(app, true);
                        app.exit(0);
                    }
                    id @ ("on" | "on30" | "on60" | "on120" | "on240" | "off") => {
                        spawn_menu_action(app, id);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    // On Windows a left click opens the panel (macOS shows the menu).
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main_window(tray.app_handle());
                    }
                })
                .build(app)?;
            #[cfg(target_os = "macos")]
            tray.set_icon_as_template(!st.on)?;
            #[cfg(not(target_os = "macos"))]
            let _ = &tray;
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the window hides it to the tray; "終了" really quits.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building anywhere")
        .run(|app, event| {
            // Graceful quits (tray menu, Cmd+Q, installer replacing us via
            // AppleScript quit) all pass through here and restore the system.
            if let tauri::RunEvent::Exit = event {
                cleanup(app, false);
            }
        });
}

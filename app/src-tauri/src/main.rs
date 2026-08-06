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

#[derive(Default)]
struct AppState {
    keepawake: Option<platform::KeepAwake>,
    timer: Option<TimerHandle>,
    fresh_install: bool,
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
    }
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
    // A new ON always supersedes any pending auto-off timer.
    cancel_timer(&app);

    tauri::async_runtime::spawn_blocking(platform::lid_disable)
        .await
        .map_err(|e| e.to_string())??;

    {
        let mut guard = lock_state(&app);
        if guard.keepawake.is_none() {
            guard.keepawake = Some(platform::KeepAwake::start()?);
        }
    }

    if let Some(secs) = duration_secs.filter(|s| *s > 0) {
        let end_ts = now_ts() + secs as i64;
        let app2 = app.clone();
        let task = tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
            // Detach ourselves first so turn_off doesn't abort this task in
            // the middle of the restore — but only if the stored handle is
            // still ours; a concurrent ON may have installed a newer timer.
            {
                let mut guard = lock_state(&app2);
                if guard.timer.as_ref().map(|t| t.end_ts) == Some(end_ts) {
                    guard.timer = None;
                }
            }
            let _ = do_turn_off(app2.clone()).await;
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
    cancel_timer(&app);
    lock_state(&app).keepawake.take(); // Drop kills the keep-awake.
    let restore = tauri::async_runtime::spawn_blocking(platform::lid_restore)
        .await
        .map_err(|e| e.to_string())?;
    let st = finish_update(&app)?;
    restore?; // Surface a restore failure after the UI state is refreshed.
    Ok(st)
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

fn cleanup(app: &AppHandle) {
    // Restore the system only if this app enabled the mode.
    let we_enabled = {
        let mut guard = lock_state(app);
        if let Some(t) = guard.timer.take() {
            t.task.abort();
        }
        guard.keepawake.take().is_some()
    };
    if we_enabled {
        let _ = platform::lid_restore();
    }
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
        .invoke_handler(tauri::generate_handler![status, setup, turn_on, turn_off])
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
            lock_state(&handle).fresh_install = fresh;
            let st = read_status(&handle);
            // The lid override outlives this process. If we come back up while
            // it is still in place the panel says ON, so make that true again
            // by re-arming the idle-sleep blocker as well.
            if st.on {
                let mut guard = lock_state(&handle);
                if guard.keepawake.is_none() {
                    guard.keepawake = platform::KeepAwake::start().ok();
                }
            }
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
                        cleanup(app);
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
                cleanup(app);
            }
        });
}

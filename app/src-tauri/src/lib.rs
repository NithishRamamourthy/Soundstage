//! Soundstage's desktop shell: the window, the tray icon, system-wide shortcuts, start with
//! Windows and keeping to a single running copy. The audio work happens in the engine
//! process (see engine.rs); this side only shows it and sends it commands.

mod engine;

use engine::Engine;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as _};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use tauri_plugin_notification::NotificationExt;

/// Only release pages of this repository are ever opened from the update link.
const RELEASES: &str = "https://github.com/NithishRamamourthy/soundstage/releases/";

/// Flags shared between the window, the tray and the engine bridge.
#[derive(Default)]
struct Shell {
    close_to_tray: AtomicBool,
    hotkeys_on: Mutex<Option<bool>>,
    hint_shown: AtomicBool,
    start_hidden: AtomicBool,
    exiting: AtomicBool,
}

/// The tray menu entries whose check marks follow the engine's state.
struct TrayItems {
    spatial: CheckMenuItem<tauri::Wry>,
    recentre: MenuItem<tauri::Wry>,
    nc: CheckMenuItem<tauri::Wry>,
    ambient: CheckMenuItem<tauri::Wry>,
    off: CheckMenuItem<tauri::Wry>,
}

fn shortcuts() -> [(Shortcut, &'static str); 3] {
    let mods = Some(Modifiers::CONTROL | Modifiers::ALT);
    [
        (Shortcut::new(mods, Code::KeyS), "toggleSpatial"),
        (Shortcut::new(mods, Code::KeyR), "recenter"),
        (Shortcut::new(mods, Code::KeyN), "hp.toggleNoise"),
    ]
}

/// Keeps the window inside the screen's usable area. On a small laptop screen at 125% or
/// 150% display scaling, the default 1180x780 window is taller than the space above the
/// taskbar, which cuts off the bottom of every page.
fn fit_to_work_area(w: &tauri::WebviewWindow) {
    let monitor = match w.current_monitor() {
        Ok(Some(m)) => m,
        _ => match w.primary_monitor() {
            Ok(Some(m)) => m,
            _ => return,
        },
    };
    let area = monitor.work_area();
    let margin = (16.0 * monitor.scale_factor()).round() as u32;
    let max_w = area.size.width.saturating_sub(margin * 2);
    let max_h = area.size.height.saturating_sub(margin * 2);
    let Ok(size) = w.outer_size() else { return };
    if max_w == 0 || max_h == 0 || (size.width <= max_w && size.height <= max_h) {
        return;
    }
    let width = size.width.min(max_w);
    let height = size.height.min(max_h);
    let _ = w.set_size(tauri::PhysicalSize::new(width, height));
    let x = area.position.x + ((area.size.width - width) / 2) as i32;
    let y = area.position.y + ((area.size.height - height) / 2) as i32;
    let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// Stops the engine cleanly and quits. Safe to call more than once.
fn exit_app(app: &AppHandle) {
    let shell = app.state::<Shell>();
    if shell.exiting.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
    app.state::<Engine>().shutdown();
    app.exit(0);
}

/// Called for every state and headphones message: keeps the tray menu, the shortcuts and
/// the close-to-tray behaviour in step with the engine's settings.
fn on_engine_message(app: &AppHandle, kind: &str, _data: &Value) {
    let engine = app.state::<Engine>();
    if kind == "state" {
        if let Some(state) = engine.state() {
            let settings = &state["settings"];
            let shell = app.state::<Shell>();
            shell
                .close_to_tray
                .store(settings["closeToTray"].as_bool().unwrap_or(true), Ordering::SeqCst);
            let want = settings["hotkeys"].as_bool().unwrap_or(true);
            let changed = {
                let mut current = shell.hotkeys_on.lock().unwrap_or_else(|e| e.into_inner());
                let changed = *current != Some(want);
                *current = Some(want);
                changed
            };
            if changed {
                apply_hotkeys(app, want);
            }
        }
    }
    sync_tray(app);
}

/// Registers or removes Ctrl+Alt+S / R / N. Tells the window if another app holds one.
fn apply_hotkeys(app: &AppHandle, on: bool) {
    let gs = app.global_shortcut();
    let mut conflict = false;
    for (shortcut, _) in shortcuts() {
        if on {
            if !gs.is_registered(shortcut) && gs.register(shortcut).is_err() {
                conflict = true;
            }
        } else if gs.is_registered(shortcut) {
            let _ = gs.unregister(shortcut);
        }
    }
    let _ = app.emit("app://hotkeys", json!({ "conflict": conflict }));
}

fn sync_tray(app: &AppHandle) {
    let Some(items) = app.try_state::<TrayItems>() else { return };
    let engine = app.state::<Engine>();
    let state = engine.state().unwrap_or(Value::Null);
    let hp = engine.headphones().unwrap_or(Value::Null);
    let _ = items.spatial.set_checked(state["isOn"].as_bool().unwrap_or(false));
    let _ = items.recentre.set_enabled(state["isRunning"].as_bool().unwrap_or(false));
    let noise = hp["connected"].as_bool().unwrap_or(false) && hp["noise"]["supported"].as_bool().unwrap_or(false);
    let mode = hp["noise"]["mode"].as_str().unwrap_or("");
    for (item, m) in [(&items.nc, "nc"), (&items.ambient, "ambient"), (&items.off, "off")] {
        let _ = item.set_enabled(noise);
        let _ = item.set_checked(noise && mode == m);
    }
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open Soundstage", true, None::<&str>)?;
    let spatial = CheckMenuItem::with_id(app, "spatial", "Spatial audio", true, false, None::<&str>)?;
    let recentre = MenuItem::with_id(app, "recentre", "Recentre", false, None::<&str>)?;
    let nc = CheckMenuItem::with_id(app, "nc", "Noise cancelling", false, false, None::<&str>)?;
    let ambient = CheckMenuItem::with_id(app, "ambient", "Ambient sound", false, false, None::<&str>)?;
    let off = CheckMenuItem::with_id(app, "off", "Noise control off", false, false, None::<&str>)?;
    let quit = MenuItem::with_id(app, "exit", "Exit", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &open,
            &PredefinedMenuItem::separator(app)?,
            &spatial,
            &recentre,
            &PredefinedMenuItem::separator(app)?,
            &nc,
            &ambient,
            &off,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;

    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip("Soundstage")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let engine = app.state::<Engine>();
            match event.id().as_ref() {
                "open" => show_main(app),
                "spatial" => {
                    engine.send_cmd("toggleSpatial");
                }
                "recentre" => {
                    engine.send_cmd("recenter");
                }
                "nc" | "ambient" | "off" => {
                    engine.send(&json!({ "cmd": "hp.setNoiseMode", "mode": event.id().as_ref() }));
                }
                "exit" => exit_app(app),
                _ => {}
            }
            // A click flips a check item's mark by itself; put the real state back.
            sync_tray(app);
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    app.manage(TrayItems { spatial, recentre, nc, ambient, off });
    Ok(())
}

// ------------------------------------------------------------------ window commands

/// Forwards a command from the window to the engine.
#[tauri::command]
fn engine_send(engine: tauri::State<'_, Engine>, message: Value) -> Result<(), String> {
    if message.get("cmd").and_then(Value::as_str).is_none() {
        return Err("A command needs a \"cmd\" name.".into());
    }
    if message["cmd"] == "shutdown" {
        return Err("Use exit_app to quit.".into());
    }
    if engine.send(&message) {
        Ok(())
    } else {
        Err("The audio engine is not running.".into())
    }
}

/// The latest state, for a window that has just loaded.
#[tauri::command]
fn engine_snapshot(engine: tauri::State<'_, Engine>) -> Value {
    engine.snapshot()
}

/// Shows the window once the page has drawn, so it never flashes white; stays hidden when
/// Soundstage was started with Windows (--tray).
#[tauri::command]
fn window_ready(app: AppHandle, shell: tauri::State<'_, Shell>) {
    if !shell.start_hidden.swap(false, Ordering::SeqCst) {
        show_main(&app);
    }
}

#[tauri::command]
fn open_release(app: AppHandle, url: String) -> Result<(), String> {
    if !url.starts_with(RELEASES) || url.contains(char::is_whitespace) {
        return Err("Only Soundstage release pages can be opened.".into());
    }
    let _ = app;
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(|e| e.to_string())
}

/// Opens Windows' own sound settings: "sound" for the Settings app, "surround" for the
/// classic Sound panel, which is the only place to pick a 5.1 or 7.1 speaker layout.
#[tauri::command]
fn open_sound_settings(which: String) -> Result<(), String> {
    match which.as_str() {
        "sound" => tauri_plugin_opener::open_url("ms-settings:sound", None::<&str>).map_err(|e| e.to_string()),
        "surround" => std::process::Command::new("control.exe")
            .arg("mmsys.cpl,,0")
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string()),
        _ => Err("Unknown settings page.".into()),
    }
}

#[tauri::command]
fn get_autostart(app: AppHandle) -> bool {
    app.autolaunch().is_enabled().unwrap_or(false)
}

#[tauri::command]
fn set_autostart(app: AppHandle, enabled: bool) -> Result<bool, String> {
    let launcher = app.autolaunch();
    let result = if enabled { launcher.enable() } else { launcher.disable() };
    result.map_err(|e| e.to_string())?;
    Ok(launcher.is_enabled().unwrap_or(enabled))
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    // Shut down off the IPC thread so the window's call returns straight away.
    std::thread::spawn(move || exit_app(&app));
}

// ---------------------------------------------------------------------------- run

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let start_hidden = std::env::args().any(|a| a == "--tray");

    let app = tauri::Builder::default()
        // A second launch (say from the Start menu while it sits in the tray) just brings
        // this window forward instead of starting a rival engine.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }
                    if let Some((_, cmd)) = shortcuts().into_iter().find(|(s, _)| s == shortcut) {
                        app.state::<Engine>().send_cmd(cmd);
                    }
                })
                .build(),
        )
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec!["--tray"])))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .manage(Engine::default())
        .manage(Shell { start_hidden: AtomicBool::new(start_hidden), ..Default::default() })
        .invoke_handler(tauri::generate_handler![
            engine_send,
            engine_snapshot,
            window_ready,
            open_release,
            open_sound_settings,
            get_autostart,
            set_autostart,
            quit_app
        ])
        .setup(|app| {
            if let Some(w) = app.get_webview_window("main") {
                fit_to_work_area(&w);
            }
            build_tray(app.handle())?;
            app.state::<Engine>().start(app.handle(), on_engine_message);
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                let shell = app.state::<Shell>();
                if shell.exiting.load(Ordering::SeqCst) {
                    return;
                }
                if shell.close_to_tray.load(Ordering::SeqCst) {
                    api.prevent_close();
                    let _ = window.hide();
                    if !shell.hint_shown.swap(true, Ordering::SeqCst) {
                        let _ = app
                            .notification()
                            .builder()
                            .title("Soundstage is still running")
                            .body("Spatial audio keeps working. Right-click the tray icon for quick actions or to exit.")
                            .show();
                    }
                } else {
                    api.prevent_close();
                    let app = app.clone();
                    std::thread::spawn(move || exit_app(&app));
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building Soundstage");

    app.run(|app, event| {
        if let RunEvent::ExitRequested { api, code, .. } = &event {
            // Leaving without going through exit_app (for example Windows signing out):
            // still shut the engine down cleanly.
            if code.is_none() && !app.state::<Shell>().exiting.load(Ordering::SeqCst) {
                api.prevent_exit();
                let app = app.clone();
                std::thread::spawn(move || exit_app(&app));
            }
        }
        if let RunEvent::Exit = event {
            app.state::<Engine>().shutdown();
        }
    });
}

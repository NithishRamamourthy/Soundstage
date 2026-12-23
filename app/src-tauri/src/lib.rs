//! Soundstage's desktop shell: the window, the tray icon, system-wide shortcuts (which the
//! user can change, see shortcuts.rs), start with Windows and keeping to a single running
//! copy. The audio work happens in the engine
//! process (see engine.rs); this side only shows it and sends it commands.

mod engine;
mod files;
mod forward;
mod ipc;
mod shortcuts;
mod updates;

use engine::Engine;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as _};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_updater::UpdaterExt;

/// Only release pages of this repository are ever opened from the update link.
const RELEASES: &str = "https://github.com/NithishRamamourthy/Soundstage/releases/";

/// Flags shared between the window, the tray and the engine bridge.
#[derive(Default)]
struct Shell {
    close_to_tray: AtomicBool,
    hotkeys: Mutex<Hotkeys>,
    /// Held while shortcuts are being registered, so two changes never interleave. The
    /// `hotkeys` lock is never held while the plugin registers: registering waits for the
    /// main thread, which may itself be waiting for `hotkeys` in the shortcut handler.
    hotkey_apply: Mutex<()>,
    hint_shown: AtomicBool,
    start_hidden: AtomicBool,
    exiting: AtomicBool,
}

/// The system-wide shortcuts: the user's choice, what is registered now, and which of them
/// another app (or Windows) already holds.
#[derive(Default)]
struct Hotkeys {
    /// The engine's Hotkeys setting, once a state has said it.
    enabled: Option<bool>,
    /// The chosen shortcuts (loaded from shortcuts.json at start, defaults otherwise).
    set: shortcuts::Set,
    /// Registered with Windows now: (shortcut, action id).
    registered: Vec<(Shortcut, &'static str)>,
    /// Actions whose shortcut could not be registered.
    conflicts: Vec<&'static str>,
    /// A problem found when loading shortcuts.json, shown once in Settings.
    load_problem: Option<String>,
}

impl Shell {
    fn hotkeys(&self) -> std::sync::MutexGuard<'_, Hotkeys> {
        self.hotkeys.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The tray menu entries whose check marks follow the engine's state.
struct TrayItems {
    spatial: CheckMenuItem<tauri::Wry>,
    recentre: MenuItem<tauri::Wry>,
    nc: CheckMenuItem<tauri::Wry>,
    ambient: CheckMenuItem<tauri::Wry>,
    off: CheckMenuItem<tauri::Wry>,
}

/// The global shortcut plugin's form of one of our shortcuts.
fn to_shortcut(b: &shortcuts::Binding) -> Option<Shortcut> {
    let mut mods = Modifiers::empty();
    if b.ctrl {
        mods |= Modifiers::CONTROL;
    }
    if b.alt {
        mods |= Modifiers::ALT;
    }
    if b.shift {
        mods |= Modifiers::SHIFT;
    }
    if b.win {
        mods |= Modifiers::SUPER;
    }
    let code: Code = b.code_name().parse().ok()?;
    Some(Shortcut::new(Some(mods), code))
}

/// Where the shell keeps the user's shortcuts: shortcuts.json in the app's config folder.
fn shortcuts_path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|d| d.join("shortcuts.json"))
}

/// Reads shortcuts.json. A missing file means the defaults; an unreadable or invalid one
/// also gives the defaults, with the reason (shown in Settings).
fn load_shortcuts(app: &AppHandle) -> (shortcuts::Set, Option<String>) {
    let defaults = shortcuts::defaults();
    let Some(path) = shortcuts_path(app) else {
        return (defaults, None);
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (defaults, None),
        Err(e) => {
            return (
                defaults,
                Some(format!(
                    "Your shortcuts could not be read ({}), so the default ones are in use.",
                    e
                )),
            )
        }
    };
    let entries: Vec<(String, String)> =
        serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}'))
            .ok()
            .and_then(|v| v.get("Bindings").and_then(Value::as_object).cloned())
            .map(|m| {
                m.into_iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string())))
                    .collect()
            })
            .unwrap_or_default();
    if entries.is_empty() {
        return (defaults, Some("Your saved shortcuts were not in a form Soundstage understands, so the default ones are in use.".into()));
    }
    let refs: Vec<(&str, &str)> = entries
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    match shortcuts::validate_set(&refs, &defaults) {
        Ok(set) => (set, None),
        Err(problems) => {
            let first = problems.first().map(|(_, m)| m.clone()).unwrap_or_default();
            (
                defaults,
                Some(format!(
                    "A saved shortcut was not valid ({}), so the default ones are in use.",
                    first
                )),
            )
        }
    }
}

fn save_shortcuts(app: &AppHandle, set: &shortcuts::Set) -> Result<(), String> {
    let path = shortcuts_path(app).ok_or("Soundstage could not find its settings folder.")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Could not create {}: {}", dir.display(), e))?;
    }
    let bindings: serde_json::Map<String, Value> = set
        .iter()
        .map(|(a, b)| (a.to_string(), json!(b.label())))
        .collect();
    let text = serde_json::to_string_pretty(&json!({ "Version": 1, "Bindings": bindings }))
        .map_err(|e| e.to_string())?;
    // Write a temporary file and move it into place, so a crash never leaves half a file.
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)
        .and_then(|_| std::fs::rename(&tmp, &path))
        .map_err(|e| format!("Could not save your shortcuts: {}", e))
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
            shell.close_to_tray.store(
                settings["closeToTray"].as_bool().unwrap_or(true),
                Ordering::SeqCst,
            );
            let want = settings["hotkeys"].as_bool().unwrap_or(true);
            let changed = {
                let mut hk = shell.hotkeys();
                let changed = hk.enabled != Some(want);
                hk.enabled = Some(want);
                changed
            };
            if changed {
                apply_hotkeys(app);
            }
        }
    }
    sync_tray(app);
}

/// Registers the chosen shortcuts when the Hotkeys setting is on, or removes them when it
/// is off, and tells the window which ones another app (or Windows) holds.
fn apply_hotkeys(app: &AppHandle) {
    let shell = app.state::<Shell>();
    let _serial = shell.hotkey_apply.lock().unwrap_or_else(|e| e.into_inner());
    let (old, set, on) = {
        let mut hk = shell.hotkeys();
        (
            std::mem::take(&mut hk.registered),
            hk.set.clone(),
            hk.enabled.unwrap_or(false),
        )
    };
    let (registered, conflicts) = register_set(app, &old, &set, on);
    let out = {
        let mut hk = shell.hotkeys();
        hk.registered = registered;
        hk.conflicts = conflicts;
        hotkeys_json(&hk)
    };
    let _ = app.emit("app://hotkeys", out);
}

/// Unregisters `old`, then registers `set` (when `on`). Returns what got registered and
/// the actions whose shortcut could not be.
fn register_set(
    app: &AppHandle,
    old: &[(Shortcut, &'static str)],
    set: &shortcuts::Set,
    on: bool,
) -> (Vec<(Shortcut, &'static str)>, Vec<&'static str>) {
    let gs = app.global_shortcut();
    for (shortcut, _) in old {
        if gs.is_registered(*shortcut) {
            let _ = gs.unregister(*shortcut);
        }
    }
    let mut registered = Vec::new();
    let mut conflicts = Vec::new();
    if on {
        for (action, binding) in set {
            match to_shortcut(binding) {
                Some(shortcut) if gs.register(shortcut).is_ok() => {
                    registered.push((shortcut, *action))
                }
                _ => conflicts.push(*action),
            }
        }
    }
    (registered, conflicts)
}

/// What the window shows about the shortcuts (get_shortcuts and the app://hotkeys event).
fn hotkeys_json(hk: &Hotkeys) -> Value {
    let labels = |set: &shortcuts::Set| -> serde_json::Map<String, Value> {
        set.iter()
            .map(|(a, b)| (a.to_string(), json!(b.label())))
            .collect()
    };
    json!({
        "enabled": hk.enabled.unwrap_or(false),
        "bindings": labels(&hk.set),
        "defaults": labels(&shortcuts::defaults()),
        "conflict": !hk.conflicts.is_empty(),
        "conflicts": hk.conflicts,
        "loadProblem": hk.load_problem,
    })
}

fn sync_tray(app: &AppHandle) {
    let Some(items) = app.try_state::<TrayItems>() else {
        return;
    };
    let engine = app.state::<Engine>();
    let state = engine.state().unwrap_or(Value::Null);
    let hp = engine.headphones().unwrap_or(Value::Null);
    let _ = items
        .spatial
        .set_checked(state["isOn"].as_bool().unwrap_or(false));
    let _ = items
        .recentre
        .set_enabled(state["isRunning"].as_bool().unwrap_or(false));
    let noise = hp["connected"].as_bool().unwrap_or(false)
        && hp["noise"]["supported"].as_bool().unwrap_or(false);
    let mode = hp["noise"]["mode"].as_str().unwrap_or("");
    for (item, m) in [
        (&items.nc, "nc"),
        (&items.ambient, "ambient"),
        (&items.off, "off"),
    ] {
        let _ = item.set_enabled(noise);
        let _ = item.set_checked(noise && mode == m);
    }
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open Soundstage", true, None::<&str>)?;
    let spatial =
        CheckMenuItem::with_id(app, "spatial", "Spatial audio", true, false, None::<&str>)?;
    let recentre = MenuItem::with_id(app, "recentre", "Recentre", false, None::<&str>)?;
    let nc = CheckMenuItem::with_id(app, "nc", "Noise cancelling", false, false, None::<&str>)?;
    let ambient =
        CheckMenuItem::with_id(app, "ambient", "Ambient sound", false, false, None::<&str>)?;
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
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    app.manage(TrayItems {
        spatial,
        recentre,
        nc,
        ambient,
        off,
    });
    Ok(())
}

// ------------------------------------------------------------------ window commands

/// Forwards a command from the window to the engine, after checking its shape and size
/// (see ipc.rs). A command with an "id" is answered by an engine://reply event.
#[tauri::command]
fn engine_send(engine: tauri::State<'_, Engine>, message: Value) -> Result<(), String> {
    ipc::check_window_message(&message)?;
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
    if !url
        .to_ascii_lowercase()
        .starts_with(&RELEASES.to_ascii_lowercase())
        || url.contains(char::is_whitespace)
    {
        return Err("Only Soundstage release pages can be opened.".into());
    }
    let _ = app;
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(|e| e.to_string())
}

/// Opens Windows' own sound settings: "sound" for the Settings app, "appsVolume" for its
/// volume mixer page (where an app's output device is chosen; the App mixer's placement
/// guide opens it), "surround" for the classic Sound panel, which is the only place to pick
/// a 5.1 or 7.1 speaker layout. Only these fixed pages: nothing from the window reaches
/// the opener.
#[tauri::command]
fn open_sound_settings(which: String) -> Result<(), String> {
    match which.as_str() {
        "sound" => tauri_plugin_opener::open_url("ms-settings:sound", None::<&str>)
            .map_err(|e| e.to_string()),
        "appsVolume" => tauri_plugin_opener::open_url("ms-settings:apps-volume", None::<&str>)
            .map_err(|e| e.to_string()),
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
    let result = if enabled {
        launcher.enable()
    } else {
        launcher.disable()
    };
    result.map_err(|e| e.to_string())?;
    Ok(launcher.is_enabled().unwrap_or(enabled))
}

/// The shortcuts, their defaults, and which ones another app holds.
#[tauri::command]
fn get_shortcuts(shell: tauri::State<'_, Shell>) -> Value {
    hotkeys_json(&shell.hotkeys())
}

/// Changes shortcuts (action id to text such as "Ctrl+Alt+S"; actions left out keep
/// theirs). Checks the rules (shortcuts.rs), registers the new set straight away when
/// shortcuts are on, and saves it. If Windows refuses a new shortcut because another app
/// holds it, nothing changes and the error names it.
#[tauri::command]
fn set_shortcuts(app: AppHandle, bindings: BTreeMap<String, String>) -> Result<Value, String> {
    if bindings.len() > shortcuts::ACTIONS.len() {
        return Err("Too many shortcuts.".into());
    }
    let shell = app.state::<Shell>();
    let _serial = shell.hotkey_apply.lock().unwrap_or_else(|e| e.into_inner());
    let entries: Vec<(&str, &str)> = bindings
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let (old_set, old_conflicts, old_registered, on) = {
        let mut hk = shell.hotkeys();
        (
            hk.set.clone(),
            hk.conflicts.clone(),
            std::mem::take(&mut hk.registered),
            hk.enabled.unwrap_or(false),
        )
    };
    let set = match shortcuts::validate_set(&entries, &old_set) {
        Ok(set) => set,
        Err(problems) => {
            shell.hotkeys().registered = old_registered;
            return Err(problems
                .into_iter()
                .map(|(_, m)| m)
                .collect::<Vec<_>>()
                .join(" "));
        }
    };
    let (registered, conflicts) = register_set(&app, &old_registered, &set, on);
    // A changed shortcut that Windows refuses belongs to another app: put the old set back
    // rather than leave an action without its shortcut. (One that was refused before and
    // did not change does not block the others.)
    let binding =
        |s: &shortcuts::Set, a: &str| s.iter().find(|(x, _)| *x == a).map(|(_, b)| b.clone());
    let newly_refused: Vec<&'static str> = conflicts
        .iter()
        .copied()
        .filter(|a| binding(&set, a) != binding(&old_set, a) || !old_conflicts.contains(a))
        .collect();
    let failure = if !newly_refused.is_empty() {
        let names: Vec<String> = newly_refused
            .iter()
            .filter_map(|a| binding(&set, a))
            .map(|b| b.label())
            .collect();
        Some(format!("{} is already in use by another app or by Windows, so your shortcuts were not changed.", names.join(" and ")))
    } else {
        save_shortcuts(&app, &set).err()
    };
    if let Some(message) = failure {
        let (back, back_conflicts) = register_set(&app, &registered, &old_set, on);
        let mut hk = shell.hotkeys();
        hk.registered = back;
        hk.conflicts = back_conflicts;
        return Err(message);
    }
    let out = {
        let mut hk = shell.hotkeys();
        hk.set = set;
        hk.registered = registered;
        hk.conflicts = conflicts;
        hk.load_problem = None;
        hotkeys_json(&hk)
    };
    let _ = app.emit("app://hotkeys", out.clone());
    Ok(out)
}

/// The folder for files the user exports (profiles, diagnostic reports):
/// Documents\Soundstage, created if needed. Returned so the window can show it.
fn user_folder_path(app: &AppHandle) -> Result<PathBuf, String> {
    let docs = app
        .path()
        .document_dir()
        .map_err(|_| "Soundstage could not find your Documents folder.".to_string())?;
    let dir = docs.join("Soundstage");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not create {}: {}", dir.display(), e))?;
    Ok(dir)
}

#[tauri::command]
fn user_folder(app: AppHandle) -> Result<String, String> {
    user_folder_path(&app).map(|p| p.display().to_string())
}

/// Opens Documents\Soundstage in File Explorer.
#[tauri::command]
fn open_user_folder(app: AppHandle) -> Result<(), String> {
    let dir = user_folder_path(&app)?;
    tauri_plugin_opener::open_path(dir, None::<&str>).map_err(|e| e.to_string())
}

/// Saves a diagnostic report (JSON the window built and the user reviewed) as
/// Documents\Soundstage\soundstage-report-<date>-<time>.json and returns its path. The
/// window chooses only the contents, never the name or folder.
#[tauri::command]
fn save_report(app: AppHandle, text: String) -> Result<String, String> {
    files::check_report(&text)?;
    let dir = user_folder_path(&app)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut path = dir.join(files::report_file_name(now, 0));
    let mut n = 1;
    while path.exists() && n < 100 {
        path = dir.join(files::report_file_name(now, n));
        n += 1;
    }
    std::fs::write(&path, text).map_err(|e| format!("Could not save the report: {}", e))?;
    Ok(path.display().to_string())
}

// ------------------------------------------------------------------------ updates
//
// One-click updates use Tauri's updater plugin from Rust only: the window gets these three
// commands and no updater permission of its own. The plugin reads latest.json from the
// endpoint in tauri.conf.json (plugins.updater), downloads the installer it names, checks its
// minisign signature against plugins.updater.pubkey and runs it; Soundstage exits and the
// installer (passive, per user, no admin) opens the new version. Without a public key, in the
// portable copy, or when anything fails, the window falls back to the release page.

/// The update found by the last update_check, waiting for the user to confirm.
#[derive(Default)]
struct Updates {
    pending: Mutex<Option<tauri_plugin_updater::Update>>,
    busy: AtomicBool,
}

/// Left in the config folder just before an update installs. The installer reopens Soundstage
/// with the arguments it had, which is --tray when it started with Windows; the marker makes
/// the window show anyway, so the user sees the new version open.
fn update_marker(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|d| d.join("show-after-update"))
}

fn update_mode_of(app: &AppHandle) -> updates::Mode {
    let installed = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(updates::is_installed))
        .unwrap_or(false);
    let config = app.config();
    let pubkey = config
        .plugins
        .0
        .get("updater")
        .and_then(|u| u.get("pubkey"))
        .and_then(Value::as_str)
        .unwrap_or("");
    updates::mode(cfg!(windows), installed, pubkey)
}

/// Plain words for the updater's errors; the window shows them and offers the release page.
fn update_error(e: tauri_plugin_updater::Error) -> String {
    use tauri_plugin_updater::Error as E;
    match e {
        E::Minisign(_) | E::Base64(_) | E::SignatureUtf8(_) => {
            "The download's signature did not match Soundstage's release key, so it was not installed.".into()
        }
        E::ReleaseNotFound | E::TargetNotFound(_) | E::TargetsNotFound(_) => {
            "This release has no one-click update attached, so it has to be downloaded from the release page.".into()
        }
        other => format!("The update could not be downloaded ({}).", other),
    }
}

/// "auto", "portable" or "manual" (see updates.rs).
#[tauri::command]
fn update_mode(app: AppHandle) -> &'static str {
    update_mode_of(&app).as_str()
}

/// Asks the update endpoint for a newer signed release. Returns {available, version, notes,
/// date}; nothing is downloaded until update_install.
#[tauri::command]
async fn update_check(app: AppHandle) -> Result<Value, String> {
    if update_mode_of(&app) != updates::Mode::Auto {
        return Ok(json!({ "available": false }));
    }
    let handle = app.clone();
    let updater = app
        .updater_builder()
        .timeout(Duration::from_secs(20))
        // Runs just before the installer starts and the updater ends this process: stop the
        // engines cleanly (puts the Windows output back, frees their files for the installer).
        .on_before_exit(move || {
            handle
                .state::<Shell>()
                .exiting
                .store(true, Ordering::SeqCst);
            if let Some(w) = handle.get_webview_window("main") {
                let _ = w.hide();
            }
            handle.state::<Engine>().shutdown();
            handle.cleanup_before_exit();
        })
        .build()
        .map_err(update_error)?;
    let found = updater.check().await.map_err(update_error)?;
    let out = match &found {
        Some(u) => json!({
            "available": true,
            "version": u.version,
            "notes": u.body.as_deref().map(|b| b.chars().take(2000).collect::<String>()),
            "date": u.date.map(|d| d.unix_timestamp()),
        }),
        None => json!({ "available": false }),
    };
    *app.state::<Updates>()
        .pending
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = found;
    Ok(out)
}

/// Downloads the update update_check found (sending app://update progress events), checks
/// its signature and runs the installer. On Windows a successful install does not return:
/// Soundstage exits and the installer opens the new version.
#[tauri::command]
async fn update_install(app: AppHandle) -> Result<(), String> {
    let updates = app.state::<Updates>();
    if updates.busy.swap(true, Ordering::SeqCst) {
        return Err("The update is already being installed.".into());
    }
    let result = install_update(&app).await;
    updates.busy.store(false, Ordering::SeqCst);
    if let Err(message) = &result {
        let _ = app.emit(
            "app://update",
            json!({ "phase": "error", "message": message }),
        );
    }
    result
}

async fn install_update(app: &AppHandle) -> Result<(), String> {
    let pending = app
        .state::<Updates>()
        .pending
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    let mut update = pending.ok_or("Check for the update again, then install it.")?;
    // The check's 20-second limit is for the small manifest, not the installer download.
    update.timeout = Some(Duration::from_secs(15 * 60));
    let (mut done, mut last) = (0u64, Instant::now() - Duration::from_secs(1));
    let progress = app.clone();
    let _ = app.emit(
        "app://update",
        json!({ "phase": "download", "downloaded": 0, "total": null }),
    );
    let bytes = update
        .download(
            |chunk, total| {
                done += chunk as u64;
                if last.elapsed() >= Duration::from_millis(100) || Some(done) == total {
                    last = Instant::now();
                    let _ = progress.emit(
                        "app://update",
                        json!({ "phase": "download", "downloaded": done, "total": total }),
                    );
                }
            },
            || {},
        )
        .await
        .map_err(update_error)?;
    let _ = app.emit("app://update", json!({ "phase": "install" }));
    let marker = update_marker(app);
    if let Some(path) = &marker {
        let _ = path.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(path, b"");
    }
    let result = update.install(bytes);
    // Only reached when the installer could not be started. By then on_before_exit may have
    // stopped the engine, so bring the window back and ask for a restart.
    if let Some(path) = &marker {
        let _ = std::fs::remove_file(path);
    }
    result.map_err(|e| {
        show_main(app);
        format!(
            "The installer could not be started ({}). Close and reopen Soundstage, then try again.",
            e
        )
    })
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
                    let action = app.state::<Shell>().hotkeys().registered.iter().find(|(s, _)| s == shortcut).map(|(_, a)| *a);
                    if let Some(cmd) = action.and_then(shortcuts::command_of) {
                        app.state::<Engine>().send_cmd(cmd);
                    }
                })
                .build(),
        )
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec!["--tray"])))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(Engine::default())
        .manage(Updates::default())
        .manage(Shell { start_hidden: AtomicBool::new(start_hidden), ..Default::default() })
        .invoke_handler(tauri::generate_handler![
            engine_send,
            engine_snapshot,
            window_ready,
            open_release,
            open_sound_settings,
            get_autostart,
            set_autostart,
            get_shortcuts,
            set_shortcuts,
            user_folder,
            open_user_folder,
            save_report,
            update_mode,
            update_check,
            update_install,
            quit_app
        ])
        .setup(|app| {
            if let Some(w) = app.get_webview_window("main") {
                fit_to_work_area(&w);
            }
            if let Some(marker) = update_marker(app.handle()) {
                if std::fs::remove_file(marker).is_ok() {
                    app.state::<Shell>().start_hidden.store(false, Ordering::SeqCst);
                }
            }
            let (set, load_problem) = load_shortcuts(app.handle());
            {
                let shell = app.state::<Shell>();
                let mut hk = shell.hotkeys();
                hk.set = set;
                hk.load_problem = load_problem;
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

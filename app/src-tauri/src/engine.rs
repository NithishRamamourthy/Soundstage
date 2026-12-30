//! The bridge to the engine, the windowless process that does the audio, head tracking and
//! headphone control. There are two: soundstage-engine (Rust, the default) and
//! soundstage-engine-classic (C#, the fallback). Both speak one JSON object per line:
//! commands go to stdin, state comes back on stdout. This module starts the chosen one,
//! restarts it if it dies, switches when the setting changes, falls back to the classic
//! engine if the new one keeps failing, forwards messages to the window and keeps the
//! latest state for the tray menu.
//!
//! On start it says `hello` with protocol 2 and records the engine's `engineInfo`
//! (protocol version and capabilities), which the window reads from the snapshot. Replies
//! to the window's own requests are forwarded as engine://reply; requests whose id starts
//! with "shell-" are this module's and are not forwarded. Every other event is forwarded
//! as engine://event with {type, data} (forward.rs), and the event types the window has
//! always used also under their own names. See docs/protocol.md.

use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// Keeps the engine's console window from flashing up.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Which engine program runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Rust,
    Classic,
}

impl Kind {
    fn exe(self) -> &'static str {
        match (self, cfg!(windows)) {
            (Kind::Rust, true) => "soundstage-engine.exe",
            (Kind::Rust, false) => "soundstage-engine",
            (Kind::Classic, true) => "soundstage-engine-classic.exe",
            (Kind::Classic, false) => "soundstage-engine-classic",
        }
    }
    fn other(self) -> Kind {
        match self {
            Kind::Rust => Kind::Classic,
            Kind::Classic => Kind::Rust,
        }
    }
    fn from_setting(v: i64) -> Kind {
        if v == 1 {
            Kind::Classic
        } else {
            Kind::Rust
        }
    }
}

#[derive(Default)]
struct Inner {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    state: Option<Value>,
    headphones: Option<Value>,
    /// The running engine's `engineInfo` (protocol, capabilities), once it has sent one.
    info: Option<Value>,
    /// The latest `health` event.
    health: Option<Value>,
    /// Why no engine could be started: the event fires before the window can listen.
    down: Option<Value>,
    restarts: Vec<Instant>,
    /// The engine running now (or last started).
    kind: Kind,
    started_at: Option<Instant>,
    /// Times the Rust engine stopped within seconds of starting, this run.
    quick_failures: u32,
    /// The Rust engine kept failing, so the classic one runs until the app restarts.
    forced_classic: bool,
    /// A switch between engines is under way; its exit is expected.
    switching: bool,
}

/// Shared handle to the engine process.
#[derive(Clone, Default)]
pub struct Engine {
    inner: Arc<Mutex<Inner>>,
    exiting: Arc<AtomicBool>,
    said_bye: Arc<AtomicBool>,
}

/// What changed in a state message, for the parts of the app outside the window.
pub type StateHook = fn(&AppHandle, &str, &Value);

impl Engine {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // A panic while holding the lock must not take the whole app down with it.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Path of an engine program: Tauri installs sidecars next to the app's own exe.
    fn engine_path(kind: Kind) -> PathBuf {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join(kind.exe())))
            .unwrap_or_else(|| PathBuf::from(kind.exe()))
    }

    /// The engine the settings ask for. Both engines keep their settings in the same file.
    fn preferred_kind() -> Kind {
        let path = std::env::var_os("APPDATA")
            .map(|a| PathBuf::from(a).join("Soundstage").join("settings.json"));
        let value = path
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok())
            .and_then(|v| v.get("Engine").and_then(Value::as_i64))
            .unwrap_or(0);
        Kind::from_setting(value)
    }

    /// Starts the engine the settings ask for (or the classic one if the new engine keeps
    /// failing) and the thread that reads its messages.
    pub fn start(&self, app: &AppHandle, hook: StateHook) {
        let forced = self.lock().forced_classic;
        let kind = if forced {
            Kind::Classic
        } else {
            Self::preferred_kind()
        };
        self.start_kind(app, hook, kind, true);
    }

    fn start_kind(&self, app: &AppHandle, hook: StateHook, kind: Kind, may_fall_back: bool) {
        let mut kind = kind;
        // A build that lacks one engine (a developer build, say) uses the other.
        if !Self::engine_path(kind).exists() && Self::engine_path(kind.other()).exists() {
            kind = kind.other();
        }
        let path = Self::engine_path(kind);
        let mut cmd = Command::new(&path);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                if may_fall_back && kind == Kind::Rust && Self::engine_path(Kind::Classic).exists()
                {
                    self.lock().forced_classic = true;
                    let _ = app.emit(
                        "engine://notice",
                        serde_json::json!({ "message": "The new audio engine could not start, so Soundstage is using the classic engine." }),
                    );
                    return self.start_kind(app, hook, Kind::Classic, false);
                }
                let message = format!(
                    "The Soundstage engine could not be started ({}). Try reinstalling Soundstage.",
                    e
                );
                let down = serde_json::json!({ "message": message, "final": true });
                self.lock().down = Some(down.clone());
                let _ = app.emit("engine://down", down);
                return;
            }
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        {
            let mut inner = self.lock();
            inner.stdin = child.stdin.take();
            inner.child = Some(child);
            inner.kind = kind;
            inner.started_at = Some(Instant::now());
            // A different (or restarted) engine: forget what the last one said about itself.
            inner.info = None;
            inner.health = None;
            inner.down = None;
        }
        self.said_bye.store(false, Ordering::SeqCst);

        if let Some(stderr) = stderr {
            let log = log_path(app);
            thread::spawn(move || copy_log(stderr, log));
        }

        if let Some(stdout) = stdout {
            let engine = self.clone();
            let app = app.clone();
            thread::spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    engine.dispatch(&app, &msg, line.len(), hook);
                }
                engine.on_exit(&app, hook);
            });
        }

        // Ask for the full picture straight away, and say which protocol this app speaks.
        static HELLO: AtomicU64 = AtomicU64::new(1);
        self.send(&serde_json::json!({
            "cmd": "hello",
            "protocol": 2,
            "client": concat!("soundstage-app ", env!("CARGO_PKG_VERSION")),
            "id": format!("{}hello-{}", crate::ipc::SHELL_ID_PREFIX, HELLO.fetch_add(1, Ordering::Relaxed)),
        }));
    }

    fn dispatch(&self, app: &AppHandle, msg: &Value, line_len: usize, hook: StateHook) {
        let kind = msg.get("type").and_then(Value::as_str).unwrap_or("");
        if line_len > crate::forward::MAX_FORWARD_BYTES {
            // No engine event is anywhere near this size; do not copy it into the window.
            eprintln!(
                "Soundstage: dropped a {} byte \"{}\" message from the engine",
                line_len, kind
            );
            return;
        }
        let data = msg.get("data").cloned().unwrap_or(Value::Null);
        // What the shell itself keeps or does, before the window hears of it.
        match kind {
            "state" => {
                self.lock().state = Some(data.clone());
                hook(app, "state", &data);
            }
            "headphones" => {
                self.lock().headphones = Some(data.clone());
                hook(app, "headphones", &data);
            }
            "engineInfo" => self.lock().info = Some(data.clone()),
            "health" => self.lock().health = Some(data.clone()),
            "reply" => {
                let own = data
                    .get("id")
                    .and_then(Value::as_str)
                    .map(|id| id.starts_with(crate::ipc::SHELL_ID_PREFIX))
                    .unwrap_or(false);
                if own {
                    if data.get("ok") == Some(&Value::Bool(false)) {
                        // The shell's own request failed; say so rather than drop it.
                        let message = data
                            .pointer("/error/message")
                            .and_then(Value::as_str)
                            .unwrap_or("The engine refused a request.");
                        let _ =
                            app.emit("engine://error", serde_json::json!({ "message": message }));
                    }
                    return;
                }
            }
            "bye" => self.said_bye.store(true, Ordering::SeqCst),
            _ => {}
        }
        // To the window: under the name it has always had, and generically as
        // engine://event {type, data} so pages can listen to any event type (forward.rs).
        let route = crate::forward::route(kind, line_len);
        if let Some(name) = route.specific {
            let _ = app.emit(name, data.clone());
        }
        if route.generic {
            let _ = app.emit(
                "engine://event",
                serde_json::json!({ "type": kind, "data": &data }),
            );
        }
        if kind == "state" {
            self.follow_engine_setting(app, &data, hook);
        }
    }

    /// When the engine setting asks for the other engine, switch to it.
    fn follow_engine_setting(&self, app: &AppHandle, state: &Value, hook: StateHook) {
        let Some(setting) = state.pointer("/settings/engine").and_then(Value::as_i64) else {
            return;
        };
        let wanted = Kind::from_setting(setting);
        let current = {
            let inner = self.lock();
            if inner.switching || (inner.forced_classic && wanted == Kind::Rust) {
                return;
            }
            inner.kind
        };
        if wanted == current
            || !Self::engine_path(wanted).exists()
            || self.exiting.load(Ordering::SeqCst)
        {
            return;
        }
        self.lock().switching = true;
        let engine = self.clone();
        let app = app.clone();
        thread::spawn(move || engine.switch_to(&app, hook, wanted));
    }

    /// Stops the running engine cleanly (it restores the Windows output and releases the
    /// headphones) and starts the other one.
    fn switch_to(&self, app: &AppHandle, hook: StateHook, kind: Kind) {
        self.said_bye.store(false, Ordering::SeqCst);
        self.send_cmd("shutdown");
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            let gone = self.lock().child.is_none();
            if gone || Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        {
            let mut inner = self.lock();
            inner.stdin = None;
            if let Some(mut child) = inner.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            inner.quick_failures = 0;
            inner.restarts.clear();
        }
        if !self.exiting.load(Ordering::SeqCst) {
            self.start_kind(app, hook, kind, false);
        }
        self.lock().switching = false;
    }

    /// The engine's stdout closed. Unless we are exiting or switching, tell the window and
    /// restart it, giving up after five restarts in ten minutes so a crash loop does not
    /// spin forever. If the new engine stops within seconds of starting twice, the classic
    /// engine takes over until the app restarts.
    fn on_exit(&self, app: &AppHandle, hook: StateHook) {
        let (switching, kind, quick) = {
            let mut inner = self.lock();
            inner.stdin = None;
            if let Some(mut child) = inner.child.take() {
                let _ = child.wait();
            }
            let quick = inner
                .started_at
                .map(|t| t.elapsed() < Duration::from_secs(20))
                .unwrap_or(false);
            (inner.switching, inner.kind, quick)
        };
        if self.exiting.load(Ordering::SeqCst) || switching {
            return;
        }
        if kind == Kind::Rust && quick && !self.said_bye.load(Ordering::SeqCst) {
            let fall_back = {
                let mut inner = self.lock();
                inner.quick_failures += 1;
                if inner.quick_failures >= 2 && Self::engine_path(Kind::Classic).exists() {
                    inner.forced_classic = true;
                    true
                } else {
                    false
                }
            };
            if fall_back {
                let _ = app.emit(
                    "engine://notice",
                    serde_json::json!({ "message": "The new audio engine stopped twice, so Soundstage is using the classic engine until you restart it." }),
                );
                let engine = self.clone();
                let app = app.clone();
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(500));
                    if !engine.exiting.load(Ordering::SeqCst) {
                        engine.start_kind(&app, hook, Kind::Classic, false);
                    }
                });
                return;
            }
        }
        let now = Instant::now();
        let allowed = {
            let mut inner = self.lock();
            inner
                .restarts
                .retain(|t| now.duration_since(*t) < Duration::from_secs(600));
            inner.restarts.push(now);
            inner.restarts.len() <= 5
        };
        let _ = app.emit(
            "engine://down",
            serde_json::json!({
                "message": if allowed { "The audio engine stopped unexpectedly. Restarting it…" }
                           else { "The audio engine keeps stopping. Restart Soundstage, and if it happens again, reinstall it." },
                "final": !allowed
            }),
        );
        if allowed {
            let engine = self.clone();
            let app = app.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(1500));
                if !engine.exiting.load(Ordering::SeqCst) {
                    engine.start(&app, hook);
                }
            });
        }
    }

    /// Sends one command to the engine. Returns false if it is not running.
    pub fn send(&self, msg: &Value) -> bool {
        let mut inner = self.lock();
        let Some(stdin) = inner.stdin.as_mut() else {
            return false;
        };
        let mut line = msg.to_string();
        line.push('\n');
        if stdin
            .write_all(line.as_bytes())
            .and_then(|_| stdin.flush())
            .is_err()
        {
            inner.stdin = None;
            return false;
        }
        true
    }

    pub fn send_cmd(&self, cmd: &str) -> bool {
        self.send(&serde_json::json!({ "cmd": cmd }))
    }

    /// The latest state and headphone messages, for a window that has just loaded.
    pub fn snapshot(&self) -> Value {
        let inner = self.lock();
        serde_json::json!({
            "state": inner.state,
            "headphones": inner.headphones,
            "forcedClassic": inner.forced_classic,
            "engineInfo": inner.info,
            "capabilities": crate::ipc::capabilities_of(inner.info.as_ref()),
            "health": inner.health,
            "down": inner.down,
        })
    }

    pub fn state(&self) -> Option<Value> {
        self.lock().state.clone()
    }

    pub fn headphones(&self) -> Option<Value> {
        self.lock().headphones.clone()
    }

    /// Asks the engine to shut down cleanly (it restores the Windows output and releases
    /// the headphones), waits briefly, and makes sure the process is gone. Safe to call twice.
    pub fn shutdown(&self) {
        if self.exiting.swap(true, Ordering::SeqCst) {
            return;
        }
        self.send_cmd("shutdown");
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if self.said_bye.load(Ordering::SeqCst) {
                break;
            }
            let gone = {
                let mut inner = self.lock();
                match inner.child.as_mut() {
                    Some(c) => matches!(c.try_wait(), Ok(Some(_))),
                    None => true,
                }
            };
            if gone {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let mut inner = self.lock();
        inner.stdin = None; // closing stdin also tells the engine to stop
        if let Some(mut child) = inner.child.take() {
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn log_path(app: &AppHandle) -> Option<PathBuf> {
    let dir = app.path().app_log_dir().ok()?;
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("engine.log"))
}

/// Copies the engine's diagnostics into engine.log, starting the file afresh once it
/// passes 1 MB so it never grows without limit.
fn copy_log(stderr: std::process::ChildStderr, path: Option<PathBuf>) {
    let Some(path) = path else {
        for _ in BufReader::new(stderr).lines() {}
        return;
    };
    let too_big = std::fs::metadata(&path)
        .map(|m| m.len() > 1_000_000)
        .unwrap_or(false);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(!too_big)
        .write(true)
        .truncate(too_big)
        .open(&path);
    let Ok(mut file) = file else {
        for _ in BufReader::new(stderr).lines() {}
        return;
    };
    for line in BufReader::new(stderr).lines() {
        let Ok(line) = line else { break };
        let _ = writeln!(file, "{}", line);
    }
}

//! The bridge to soundstage-engine, the windowless C# process that does the audio, head
//! tracking and headphone control. It speaks one JSON object per line: commands go to its
//! stdin, state comes back on its stdout. This module starts it, restarts it if it dies,
//! forwards its messages to the window and keeps the latest state for the tray menu.

use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// Keeps the engine's console window from flashing up.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Default)]
struct Inner {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    state: Option<Value>,
    headphones: Option<Value>,
    restarts: Vec<Instant>,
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

    /// Path of soundstage-engine.exe: Tauri installs sidecars next to the app's own exe.
    fn engine_path() -> PathBuf {
        let name = if cfg!(windows) { "soundstage-engine.exe" } else { "soundstage-engine" };
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join(name)))
            .unwrap_or_else(|| PathBuf::from(name))
    }

    /// Starts the engine and the thread that reads its messages.
    pub fn start(&self, app: &AppHandle, hook: StateHook) {
        let path = Self::engine_path();
        let mut cmd = Command::new(&path);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let message = format!("The Soundstage engine could not be started ({}). Try reinstalling Soundstage.", e);
                let _ = app.emit("engine://down", serde_json::json!({ "message": message, "final": true }));
                return;
            }
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        {
            let mut inner = self.lock();
            inner.stdin = child.stdin.take();
            inner.child = Some(child);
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
                    let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
                    engine.dispatch(&app, &msg, hook);
                }
                engine.on_exit(&app, hook);
            });
        }

        // Ask for the full picture straight away.
        self.send(&serde_json::json!({ "cmd": "hello" }));
    }

    fn dispatch(&self, app: &AppHandle, msg: &Value, hook: StateHook) {
        let kind = msg.get("type").and_then(Value::as_str).unwrap_or("");
        let data = msg.get("data").cloned().unwrap_or(Value::Null);
        match kind {
            "status" => {
                let _ = app.emit("engine://status", data);
            }
            "state" => {
                self.lock().state = Some(data.clone());
                hook(app, "state", &data);
                let _ = app.emit("engine://state", data);
            }
            "headphones" => {
                self.lock().headphones = Some(data.clone());
                hook(app, "headphones", &data);
                let _ = app.emit("engine://headphones", data);
            }
            "error" | "fatal" => {
                let _ = app.emit("engine://error", data);
            }
            "bye" => self.said_bye.store(true, Ordering::SeqCst),
            _ => {}
        }
    }

    /// The engine's stdout closed. Unless we are exiting, tell the window and restart it,
    /// giving up after five restarts in ten minutes so a crash loop does not spin forever.
    fn on_exit(&self, app: &AppHandle, hook: StateHook) {
        {
            let mut inner = self.lock();
            inner.stdin = None;
            if let Some(mut child) = inner.child.take() {
                let _ = child.wait();
            }
        }
        if self.exiting.load(Ordering::SeqCst) {
            return;
        }
        let now = Instant::now();
        let allowed = {
            let mut inner = self.lock();
            inner.restarts.retain(|t| now.duration_since(*t) < Duration::from_secs(600));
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
        let Some(stdin) = inner.stdin.as_mut() else { return false };
        let mut line = msg.to_string();
        line.push('\n');
        if stdin.write_all(line.as_bytes()).and_then(|_| stdin.flush()).is_err() {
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
        serde_json::json!({ "state": inner.state, "headphones": inner.headphones })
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
    let too_big = std::fs::metadata(&path).map(|m| m.len() > 1_000_000).unwrap_or(false);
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

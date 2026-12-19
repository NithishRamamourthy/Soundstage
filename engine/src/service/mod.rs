//! The windowless engine process the Tauri app talks to over stdin and stdout.

pub mod app;
pub mod headphones;
pub mod protocol;
pub mod settings;
pub mod update;

use protocol::{log, Args};
use serde_json::{json, Value};
use std::io::BufRead;

/// Runs until the app asks the engine to shut down or closes its stdin.
pub fn run() -> i32 {
    std::panic::set_hook(Box::new(|info| {
        // Commands that panic are caught and reported by the command loop; this only
        // records where it happened.
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown error".into());
        log(&format!("panic: {} at {:?}", message, info.location()));
    }));

    let (app, rx) = app::AppService::new();
    let poster = app.poster();
    let headphones = app.headphones.clone();
    let _ = std::thread::Builder::new().name("stdin".into()).spawn(move || {
        let stdin = std::io::stdin();
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(&line) {
                Ok(v) if v.is_object() => app::AppService::handle(&poster, &headphones, Args(v)),
                Ok(_) => {}
                Err(e) => log(&format!("bad message: {}", e)),
            }
        }
        // The app closed our stdin: it has exited (or crashed). Shut down cleanly so the
        // Windows output is restored and the headphones are released.
        app::AppService::handle(&poster, &headphones, Args(json!({ "cmd": "shutdown" })));
    });
    app.run(rx);
    0
}

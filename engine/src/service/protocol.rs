//! The line protocol between the app and this engine.
//!
//! App -> engine: one JSON object per line on stdin, {"cmd": "...", ...arguments}.
//! Engine -> app: one JSON object per line on stdout, {"type": "...", "data": {...}}.
//! Nothing else is ever written to stdout; diagnostics go to stderr.

use serde_json::{json, Value};
use std::io::Write;
use std::sync::Mutex;

static OUT: Mutex<()> = Mutex::new(());

/// Sends one event to the app. Safe to call from any thread.
pub fn emit(kind: &str, data: Value) {
    let line = json!({ "type": kind, "data": data }).to_string();
    let _g = OUT.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = std::io::stdout().lock();
    // If the app has gone, writing fails; the stdin loop ends shortly after.
    let _ = out.write_all(line.as_bytes());
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

pub fn log(message: &str) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let secs = (now / 1000) % 86400;
    eprintln!("{:02}:{:02}:{:02}.{:03} {}", secs / 3600, (secs / 60) % 60, secs % 60, now % 1000, message);
}

/// Typed access to one command's arguments.
pub struct Args(pub Value);

impl Args {
    pub fn cmd(&self) -> String {
        self.str("cmd").unwrap_or_default()
    }
    pub fn str(&self, name: &str) -> Option<String> {
        self.0.get(name).and_then(Value::as_str).map(str::to_string)
    }
    pub fn bool_or(&self, name: &str, fallback: bool) -> bool {
        self.0.get(name).and_then(Value::as_bool).unwrap_or(fallback)
    }
    pub fn num(&self, name: &str) -> Option<f64> {
        self.0.get(name).and_then(Value::as_f64).filter(|v| v.is_finite())
    }
    pub fn int_or(&self, name: &str, fallback: i32) -> i32 {
        self.num(name).map(|v| v.round() as i32).unwrap_or(fallback)
    }
    pub fn ints(&self, name: &str) -> Vec<i32> {
        self.0
            .get(name)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_f64).filter(|v| v.is_finite()).map(|v| v.round() as i32).collect())
            .unwrap_or_default()
    }
}

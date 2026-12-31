//! The line protocol between the app and this engine. docs/protocol.md is the reference.
//!
//! App -> engine: one JSON object per line on stdin, {"cmd": "...", ...arguments}.
//! Engine -> app: one JSON object per line on stdout, {"type": "...", "data": {...}}.
//! Nothing else is ever written to stdout; diagnostics go to stderr.
//!
//! Protocol 2 adds, without changing what protocol 1 clients see: an optional request
//! "id" on any command, answered by exactly one {"type":"reply"} event; structured error
//! codes; limits on line length and JSON nesting; argument checks; `hello` answered with an
//! `engineInfo` event listing capabilities; and a `health` event every few seconds.

use super::validate;
use serde_json::{json, Map, Value};
use std::cell::Cell;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// The protocol version this engine speaks.
pub const PROTOCOL: u32 = 2;
/// The oldest client protocol it still serves (a client that sends no version is 1).
pub const MIN_PROTOCOL: u32 = 1;
/// Longest accepted command line in bytes; longer lines are skipped without being stored.
pub const MAX_LINE_BYTES: usize = 64 * 1024;
/// Deepest accepted nesting of objects and arrays in one command.
pub const MAX_DEPTH: usize = 32;
/// Longest accepted string request id.
pub const MAX_ID_CHARS: usize = 128;
/// Longest accepted string argument.
const MAX_STRING_ARG: usize = 4096;

/// Feature strings reported in `engineInfo`. One per line, so features added later merge
/// cleanly.
const CAPABILITIES: &[&str] = &[
    "protocol.ids",
    "protocol.errors",
    "protocol.health",
    "settings.schema",
    "profiles",
    "profiles.importExport",
    "profiles.auto",
    "headphones",
    "audio.diagnostics",
    "audio.recovery",
    "audio.buffering",
    "audio.formats",
    "tracking.diagnostics",
    "tracking.config",
    "gameView",
    "spatial.layouts",
    "spatial.liveSwitch",
    "hrtf.library",
    "spatial.layoutReply",
    "hrtf.libraryReply",
    "hrtf.sofaImport",
    "fx.chain",
    "fx.spectrum",
    "fx.audition",
    "room.acoustics",
    "room.impulseResponse",
    "devices.management",
    "devices.capabilities",
    "devices.batteryAlerts",
    "devices.presets",
    "calibration.listeningTest",
    "calibration.history",
    "calibration.headphoneCorrection",
    "sound.defaults",
    "output.switchBack",
    "mixer.sessions",
    "mixer.groups",
];

pub fn capabilities() -> Vec<&'static str> {
    let mut c = CAPABILITIES.to_vec();
    // Depends on the Windows build, so it is decided at run time.
    if crate::mixer::process_loopback_supported() {
        c.push("mixer.processLoopback");
    }
    c
}

static OUT: Mutex<()> = Mutex::new(());

/// Sends one event to the app. Safe to call from any thread.
pub fn emit(kind: &str, data: Value) {
    let line = json!({ "type": kind, "data": data }).to_string();
    #[cfg(not(desktop))]
    if crate::phone::event(&line) {
        return;
    }
    let _g = OUT.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = std::io::stdout().lock();
    // If the app has gone, writing fails; the stdin loop ends shortly after.
    let _ = out.write_all(line.as_bytes());
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

pub fn log(message: &str) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    #[cfg(not(desktop))]
    if crate::phone::event(&json!({ "type": "log", "data": message }).to_string()) {
        return;
    }
    let secs = (now / 1000) % 86400;
    eprintln!(
        "{:02}:{:02}:{:02}.{:03} {}",
        secs / 3600,
        (secs / 60) % 60,
        secs % 60,
        now % 1000,
        message
    );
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
        self.0
            .get(name)
            .and_then(Value::as_bool)
            .unwrap_or(fallback)
    }
    pub fn num(&self, name: &str) -> Option<f64> {
        self.0
            .get(name)
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
    }
    pub fn int_or(&self, name: &str, fallback: i32) -> i32 {
        self.num(name).map(|v| v.round() as i32).unwrap_or(fallback)
    }
    pub fn ints(&self, name: &str) -> Vec<i32> {
        self.0
            .get(name)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_f64)
                    .filter(|v| v.is_finite())
                    .map(|v| v.round() as i32)
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl Clone for Args {
    fn clone(&self) -> Self {
        Args(self.0.clone())
    }
}

// ------------------------------------------------------------------------- errors

/// Machine-readable error codes in replies and `protocolError` events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    /// The line is not valid JSON.
    BadJson,
    /// The line is JSON but not an object.
    NotObject,
    /// The line is longer than MAX_LINE_BYTES.
    LineTooLong,
    /// Objects and arrays nest deeper than MAX_DEPTH.
    TooDeep,
    /// No command by that name.
    UnknownCommand,
    /// A missing or wrongly typed argument, or a value out of range.
    InvalidArgument,
    /// The command queue is full; try again shortly.
    Busy,
    /// The audio device the command names is not present.
    DeviceNotFound,
    /// The named thing (a profile, say) does not exist.
    NotFound,
    /// Something by that name already exists.
    AlreadyExists,
    /// This engine does not support the command or the file's format.
    Unsupported,
    /// Reading or writing a file failed.
    Io,
    /// Something went wrong inside the engine.
    Internal,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Code::BadJson => "bad_json",
            Code::NotObject => "not_object",
            Code::LineTooLong => "line_too_long",
            Code::TooDeep => "too_deep",
            Code::UnknownCommand => "unknown_command",
            Code::InvalidArgument => "invalid_argument",
            Code::Busy => "busy",
            Code::DeviceNotFound => "device_not_found",
            Code::NotFound => "not_found",
            Code::AlreadyExists => "already_exists",
            Code::Unsupported => "unsupported",
            Code::Io => "io",
            Code::Internal => "internal",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CmdError {
    pub code: Code,
    pub message: String,
}

impl CmdError {
    pub fn new(code: Code, message: impl Into<String>) -> CmdError {
        CmdError {
            code,
            message: message.into(),
        }
    }
    pub fn invalid(message: impl Into<String>) -> CmdError {
        CmdError::new(Code::InvalidArgument, message)
    }
    pub fn to_json(&self) -> Value {
        json!({ "code": self.code.as_str(), "message": self.message })
    }
}

/// The data of a successful reply event.
pub fn reply_ok(id: &Value, result: Value) -> Value {
    json!({ "id": id, "ok": true, "result": result })
}

/// The data of a failed reply event.
pub fn reply_err(id: &Value, error: &CmdError) -> Value {
    json!({ "id": id, "ok": false, "error": error.to_json() })
}

// ---------------------------------------------------------------------- responder

type Sink = fn(&str, Value);

/// Answers one command. A command that carried an id gets exactly one reply: `ok` or `err`
/// consume the responder, and one dropped unanswered (its job never ran because the engine
/// was shutting down, or it panicked) answers with an `internal` error. Without an id it
/// sends nothing, so protocol 1 clients see no replies.
pub struct Responder {
    id: Option<Value>,
    sink: Sink,
}

impl Responder {
    pub fn new(id: Option<Value>) -> Responder {
        Responder { id, sink: emit }
    }
    #[cfg(test)]
    pub fn with_sink(id: Option<Value>, sink: Sink) -> Responder {
        Responder { id, sink }
    }
    pub fn has_id(&self) -> bool {
        self.id.is_some()
    }
    pub fn ok(mut self, result: Value) {
        if let Some(id) = self.id.take() {
            (self.sink)("reply", reply_ok(&id, result));
        }
    }
    pub fn err(mut self, error: CmdError) {
        record_error(error.code.as_str(), &error.message);
        if let Some(id) = self.id.take() {
            (self.sink)("reply", reply_err(&id, &error));
        } else {
            log(&format!("{}: {}", error.code.as_str(), error.message));
        }
    }
    pub fn finish(self, result: Result<Value, CmdError>) {
        match result {
            Ok(v) => self.ok(v),
            Err(e) => self.err(e),
        }
    }
}

impl Drop for Responder {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            let e = CmdError::new(
                Code::Internal,
                "The command did not finish (the engine stopped or the command failed).",
            );
            record_error(e.code.as_str(), &e.message);
            (self.sink)("reply", reply_err(&id, &e));
        }
    }
}

// -------------------------------------------------------------------- statistics

static STARTED: OnceLock<Instant> = OnceLock::new();
static COMMANDS: AtomicU64 = AtomicU64::new(0);
static PROTOCOL_ERRORS: AtomicU64 = AtomicU64::new(0);
static LAST_ERROR: Mutex<Option<(String, String, u64)>> = Mutex::new(None);

fn uptime_secs() -> u64 {
    STARTED.get_or_init(Instant::now).elapsed().as_secs()
}

/// Marks the engine's start; uptime in `health` counts from here.
pub fn mark_started() {
    let _ = STARTED.get_or_init(Instant::now);
}

pub fn count_command() {
    COMMANDS.fetch_add(1, Ordering::Relaxed);
}

/// Remembers the latest error for the `health` event. Control plane only.
pub fn record_error(code: &str, message: &str) {
    let at = uptime_secs();
    *LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((code.to_string(), message.to_string(), at));
}

/// Reports a message that could not be tied to a request id: logged, counted, and sent
/// as a `protocolError` event.
pub fn protocol_error(error: &CmdError) {
    PROTOCOL_ERRORS.fetch_add(1, Ordering::Relaxed);
    record_error(error.code.as_str(), &error.message);
    log(&format!(
        "bad message ({}): {}",
        error.code.as_str(),
        error.message
    ));
    emit("protocolError", error.to_json());
}

/// The data of a `health` event. All values are measured by the engine itself.
pub fn health(engine: &str, pending_commands: usize) -> Value {
    let last = LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner()).clone();
    json!({
        "engine": engine,
        "protocol": PROTOCOL,
        "uptimeSec": uptime_secs(),
        "pendingCommands": pending_commands,
        "commandsHandled": COMMANDS.load(Ordering::Relaxed),
        "protocolErrors": PROTOCOL_ERRORS.load(Ordering::Relaxed),
        "lastError": last.map(|(code, message, at)| json!({ "code": code, "message": message, "atSec": at })),
    })
}

// ---------------------------------------------------------- unknown command marker

thread_local! {
    static UNKNOWN: Cell<bool> = const { Cell::new(false) };
}

/// Called by a command handler's fallback arm: the command was not recognised. The stdin
/// thread checks this right after the handler returns, to answer with `unknown_command`.
pub fn mark_unknown_command() {
    UNKNOWN.with(|u| u.set(true));
}

pub fn take_unknown_command() -> bool {
    UNKNOWN.with(|u| u.replace(false))
}

thread_local! {
    static REJECTED: Cell<Option<String>> = const { Cell::new(None) };
}

/// Called on the command thread by a handler that refused the command it was given (an
/// unknown setting key, say); the request's reply then reports it as `invalid_argument`.
pub fn mark_rejected(reason: String) {
    REJECTED.with(|r| r.set(Some(reason)));
}

pub fn take_rejected() -> Option<String> {
    REJECTED.with(|r| r.take())
}

thread_local! {
    static FAILED: Cell<Option<String>> = const { Cell::new(None) };
}

/// Called by the command loop when a job panicked; the request's reply then reports it as
/// `internal` instead of success.
pub fn mark_failed(reason: String) {
    FAILED.with(|r| r.set(Some(reason)));
}

pub fn take_failed() -> Option<String> {
    FAILED.with(|r| r.take())
}

// --------------------------------------------------------------------- line reader

pub enum Line {
    Text(String),
    /// A line over the limit was skipped; its length in bytes.
    TooLong(usize),
    NotUtf8,
    Eof,
}

/// Reads one line of at most `max` bytes. A longer line is consumed and dropped as it
/// arrives, never stored, so a client that sends megabytes without a newline cannot make
/// the engine buffer them. `buf` is reused between calls.
pub fn read_line_capped<R: BufRead>(
    reader: &mut R,
    max: usize,
    buf: &mut Vec<u8>,
) -> std::io::Result<Line> {
    buf.clear();
    let mut total = 0usize;
    loop {
        let available = match reader.fill_buf() {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if available.is_empty() {
            if total == 0 {
                return Ok(Line::Eof);
            }
            break;
        }
        let (chunk, used, end) = match available.iter().position(|&b| b == b'\n') {
            Some(i) => (&available[..i], i + 1, true),
            None => (available, available.len(), false),
        };
        if total + chunk.len() <= max {
            buf.extend_from_slice(chunk);
        }
        total += chunk.len();
        reader.consume(used);
        if end {
            break;
        }
    }
    if total > max {
        buf.clear();
        return Ok(Line::TooLong(total));
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    match std::str::from_utf8(buf) {
        Ok(s) => Ok(Line::Text(s.to_string())),
        Err(_) => Ok(Line::NotUtf8),
    }
}

// ------------------------------------------------------------------------ requests

/// One parsed command.
pub struct Request {
    pub cmd: String,
    pub id: Option<Value>,
    pub args: Args,
}

/// A line that could not be accepted, with the request id if one could be read.
#[derive(Debug)]
pub struct Rejected {
    pub id: Option<Value>,
    pub error: CmdError,
}

/// `selectOutput` and `selectSource` have always used "id" for the device. For them the
/// device goes in "deviceId" and "id" is the request id; if "deviceId" is absent, "id" is
/// the device (protocol 1) and the command has no request id.
fn uses_legacy_device_id(cmd: &str) -> bool {
    matches!(cmd, "selectOutput" | "selectSource")
}

fn check_id(id: &Value) -> Result<(), CmdError> {
    match id {
        Value::String(s) if !s.is_empty() && s.chars().count() <= MAX_ID_CHARS => Ok(()),
        Value::Number(_) => Ok(()),
        _ => Err(CmdError::invalid(format!(
            "\"id\" must be a number or a non-empty string of at most {} characters.",
            MAX_ID_CHARS
        ))),
    }
}

/// Parses and shapes one command line: limits, JSON, object, `cmd`, request id.
pub fn parse_request(line: &str) -> Result<Request, Rejected> {
    if line.len() > MAX_LINE_BYTES {
        return Err(Rejected {
            id: None,
            error: CmdError::new(
                Code::LineTooLong,
                format!("Commands can be at most {} bytes.", MAX_LINE_BYTES),
            ),
        });
    }
    if validate::json_depth(line) > MAX_DEPTH {
        return Err(Rejected {
            id: None,
            error: CmdError::new(
                Code::TooDeep,
                format!("Commands can nest at most {} levels.", MAX_DEPTH),
            ),
        });
    }
    let value: Value = serde_json::from_str(line).map_err(|e| Rejected {
        id: None,
        error: CmdError::new(Code::BadJson, e.to_string()),
    })?;
    let Value::Object(mut obj) = value else {
        return Err(Rejected {
            id: None,
            error: CmdError::new(Code::NotObject, "A command must be a JSON object."),
        });
    };
    let cmd = obj
        .get("cmd")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let id = if uses_legacy_device_id(&cmd) {
        if obj.contains_key("deviceId") {
            // Hand the handler the device under the name it has always read.
            let device = obj.get("deviceId").cloned().unwrap_or(Value::Null);
            obj.insert("id".into(), device).filter(|v| !v.is_null())
        } else {
            None
        }
    } else {
        obj.get("id").cloned().filter(|v| !v.is_null())
    };
    if let Some(id) = &id {
        if let Err(error) = check_id(id) {
            return Err(Rejected {
                id: Some(Value::Null),
                error,
            });
        }
    }
    if cmd.is_empty() || cmd.len() > 64 {
        return Err(Rejected {
            id,
            error: CmdError::invalid("A command needs a \"cmd\" name of 1 to 64 characters."),
        });
    }
    Ok(Request {
        cmd,
        id,
        args: Args(Value::Object(obj)),
    })
}

// ---------------------------------------------------------------- argument checks

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ty {
    Str,
    Bool,
    Num,
    /// An array of up to 64 numbers.
    Ints,
    /// A boolean, number or string.
    Scalar,
}

type Spec = &'static [(&'static str, Ty, bool)];

/// The arguments each known command takes: (name, type, required). None for a command
/// this table does not know, which the handlers then decide about.
fn spec(cmd: &str) -> Option<Spec> {
    use Ty::*;
    Some(match cmd {
        "hello" => &[("protocol", Num, false), ("client", Str, false)],
        "refreshDevices" => &[("force", Bool, false)],
        "selectOutput" | "selectSource" => &[("id", Str, true)],
        "setSpatial" | "directCompare" => &[("on", Bool, true)],
        "toggleSpatial" | "testSound" | "recenter" | "fixTracker" | "dismissError" | "shutdown" => {
            &[]
        }
        "setSetting" => &[("key", Str, true), ("value", Scalar, true)],
        "hp.connect" | "hp.toggleNoise" | "hp.powerOff" => &[],
        "hp.noise" => &[
            ("mode", Str, false),
            ("ambientLevel", Num, false),
            ("focusOnVoice", Bool, false),
            ("autoAmbient", Bool, false),
        ],
        "hp.setNoiseMode" => &[("mode", Str, true)],
        "hp.eqPreset" | "hp.priority" | "hp.autoPowerOff" | "hp.volume" | "hp.noiseButton"
        | "hp.voiceAssistant" => &[("value", Num, true)],
        "hp.listeningMode" => &[("mode", Str, true), ("roomSize", Num, false)],
        "hp.eqBands" => &[("steps", Ints, true)],
        "hp.speakToChat" | "hp.dsee" | "hp.pauseWhenRemoved" => &[("on", Bool, true)],
        "hp.switch" => &[("slot", Num, true), ("on", Bool, true)],
        "audio.diagnostics" | "audio.retry" => &[],
        "audio.setBuffering" => &[
            ("queueMs", Num, false),
            ("maxQueueMs", Num, false),
            ("outputMs", Num, false),
            ("adaptive", Bool, false),
        ],
        "tracking.recenter" | "tracking.snapshot" => &[],
        "tracking.setConfig" => &[
            ("mode", Str, false),
            ("sensitivity", Num, false),
            ("smoothing", Num, false),
            ("predictionStrength", Num, false),
            ("invertYaw", Bool, false),
            ("invertPitch", Bool, false),
            ("invertRoll", Bool, false),
            ("pitchEnabled", Bool, false),
            ("rollEnabled", Bool, false),
        ],
        "gameView.setConfig" => &[
            ("enabled", Bool, false),
            ("mode", Str, false),
            ("gain", Num, false),
            ("invertYaw", Bool, false),
            ("invertPitch", Bool, false),
            ("angle", Num, false),
            ("leftKey", Str, false),
            ("rightKey", Str, false),
        ],
        "spatial.getLayout" | "hrtf.list" => &[],
        "spatial.setLayout" => &[
            ("preset", Str, false),
            ("airAbsorption", Bool, false),
            ("nearField", Bool, false),
            ("propagationDelay", Bool, false),
        ],
        "spatial.testSpeaker" => &[("channel", Str, true)],
        "hrtf.validate" => &[("path", Str, true)],
        "hrtf.import" => &[
            ("path", Str, true),
            ("name", Str, false),
            ("dataset", Str, false),
            ("subject", Str, false),
            ("licence", Str, false),
            ("sourceUrl", Str, false),
            ("attribution", Str, false),
            ("select", Bool, false),
        ],
        // The profile is "profileId", or "id" without a request id (protocol 1); the handler reports a missing one.
        "hrtf.export" => &[
            ("profileId", Str, false),
            ("path", Str, true),
            ("overwrite", Bool, false),
        ],
        "hrtf.remove" => &[("profileId", Str, false)],
        "hrtf.preview" => &[("profileId", Str, false), ("stop", Bool, false)],
        "fx.get" | "fx.reset" | "fx.presets" | "room.get" | "room.clearIr" => &[],
        "fx.savePreset" | "fx.deletePreset" => &[("name", Str, true)],
        "fx.import" | "fx.export" | "room.importIr" => &[("path", Str, true)],
        "fx.spectrum" | "room.compare" => &[("on", Bool, true)],
        "fx.audition" => &[
            ("on", Bool, true),
            ("gains", Ints, false),
            ("music", Bool, false),
        ],
        "profile.list" => &[],
        "profile.create" => &[("name", Str, true), ("from", Str, false)],
        "profile.apply" | "profile.delete" | "profile.saveCurrent" => &[("name", Str, true)],
        "profile.duplicate" | "profile.rename" => &[("name", Str, true), ("newName", Str, true)],
        "profile.import" => &[
            ("path", Str, true),
            ("name", Str, false),
            ("overwrite", Bool, false),
        ],
        "profile.export" => &[
            ("name", Str, true),
            ("path", Str, true),
            ("overwrite", Bool, false),
        ],
        // "rules" is a list of {app, profile}, and "revertTo" may be null; checked by the handler.
        "profile.autoGet" => &[],
        "profile.autoSet" => &[("enabled", Bool, false), ("revertTo", Str, false)],
        "devices.list" | "devices.capabilities" => &[],
        "devices.select" => &[("deviceId", Str, true)],
        "devices.setBatteryAlerts" => &[("enabled", Bool, false), ("thresholds", Ints, false)],
        "devices.setAllowUnverified" => &[("on", Bool, true)],
        "devices.savePreset" | "devices.applyPreset" | "devices.deletePreset" => {
            &[("name", Str, true)]
        }
        // "profiles" and "tests" are lists of strings, checked by the handler.
        "calib.start" => &[("trials", Num, false)],
        "calib.answer" => &[
            ("trial", Num, true),
            ("azimuth", Num, true),
            ("elevation", Num, true),
            ("distanceBin", Str, false),
        ],
        "calib.status" | "calib.next" | "calib.replay" | "calib.stop" | "calib.history" => &[],
        "calib.result" => &[("runId", Str, false)],
        "calib.apply" => &[("profile", Str, true), ("runId", Str, false)],
        "defaults.get" => &[],
        "defaults.set" => &[("enabled", Bool, true)],
        "output.switchBack" | "output.keep" => &[],
        "mixer.list" => &[],
        "mixer.subscribe" => &[("on", Bool, true)],
        "mixer.setVolume" => &[
            ("pid", Num, false),
            ("sessionKey", Str, false),
            ("volume", Num, true),
        ],
        "mixer.setMute" => &[
            ("pid", Num, false),
            ("sessionKey", Str, false),
            ("mute", Bool, true),
        ],
        "mixer.setSolo" => &[("pid", Num, true), ("on", Bool, true)],
        "mixer.setApp" => &[
            ("exe", Str, true),
            ("reset", Bool, false),
            ("mute", Bool, false),
        ],
        "mixer.setGroup" => &[
            ("name", Str, true),
            ("newName", Str, false),
            ("azimuth", Num, false),
            ("elevation", Num, false),
            ("distance", Num, false),
            ("gainDb", Num, false),
            ("width", Num, false),
            ("spatialise", Bool, false),
        ],
        "mixer.removeGroup" => &[("name", Str, true)],
        "mixer.setRule" => &[("exe", Str, true), ("group", Str, true)],
        _ => return None,
    })
}

/// The value type of each `setSetting` key this engine knows. A key not listed here is
/// passed to the handler, which reports it if it does not know it either.
fn setting_type(key: &str) -> Option<Ty> {
    Some(match key {
        "measuredModel" | "matchDirect" | "tracking" | "autoCenter" | "autoSwitchOutput"
        | "closeToTray" | "hotkeys" | "checkForUpdates" => Ty::Bool,
        "roomPercent" | "predictionMs" | "latency" | "engine" => Ty::Num,
        "earProfile" => Ty::Str,
        _ => return None,
    })
}

fn type_ok(v: &Value, ty: Ty) -> bool {
    match ty {
        Ty::Str => v
            .as_str()
            .map(|s| s.len() <= MAX_STRING_ARG)
            .unwrap_or(false),
        Ty::Bool => v.is_boolean(),
        Ty::Num => v.as_f64().map(f64::is_finite).unwrap_or(false),
        Ty::Ints => v
            .as_array()
            .map(|a| a.len() <= 64 && a.iter().all(|x| x.is_number()))
            .unwrap_or(false),
        Ty::Scalar => {
            v.is_boolean()
                || v.is_number()
                || v.as_str()
                    .map(|s| s.len() <= MAX_STRING_ARG)
                    .unwrap_or(false)
        }
    }
}

fn ty_name(ty: Ty) -> &'static str {
    match ty {
        Ty::Str => "a string",
        Ty::Bool => "true or false",
        Ty::Num => "a number",
        Ty::Ints => "an array of up to 64 numbers",
        Ty::Scalar => "a boolean, number or string",
    }
}

/// True if this engine's argument table knows the command.
pub fn is_known(cmd: &str) -> bool {
    spec(cmd).is_some()
}

/// Checks a known command's arguments. Unknown commands pass (Ok); see `is_known`.
pub fn check_args(cmd: &str, args: &Map<String, Value>) -> Result<(), CmdError> {
    let Some(spec) = spec(cmd) else { return Ok(()) };
    for &(name, ty, required) in spec {
        match args.get(name) {
            None | Some(Value::Null) if required => {
                return Err(CmdError::invalid(format!(
                    "\"{}\" needs \"{}\".",
                    cmd, name
                )))
            }
            None | Some(Value::Null) => {}
            Some(v) if !type_ok(v, ty) => {
                return Err(CmdError::invalid(format!(
                    "\"{}\" must be {}.",
                    name,
                    ty_name(ty)
                )))
            }
            Some(_) => {}
        }
    }
    let s = |k: &str| args.get(k).and_then(Value::as_str);
    match cmd {
        "hp.noise" | "hp.setNoiseMode" => {
            if let Some(m) = s("mode") {
                if !matches!(m, "nc" | "ambient" | "off") {
                    return Err(CmdError::invalid(
                        "\"mode\" must be \"nc\", \"ambient\" or \"off\".",
                    ));
                }
            }
        }
        "hp.listeningMode" => {
            if !s("mode").is_some_and(|m| matches!(m, "standard" | "backgroundMusic" | "cinema")) {
                return Err(CmdError::invalid(
                    "\"mode\" must be \"standard\", \"backgroundMusic\" or \"cinema\".",
                ));
            }
        }
        "calib.answer" => {
            if let Some(d) = s("distanceBin") {
                if !matches!(d, "near" | "far") {
                    return Err(CmdError::invalid(
                        "\"distanceBin\" must be \"near\" or \"far\".",
                    ));
                }
            }
        }
        "profile.create" => {
            if let Some(f) = s("from") {
                if !matches!(f, "current" | "default") {
                    return Err(CmdError::invalid(
                        "\"from\" must be \"current\" or \"default\".",
                    ));
                }
            }
        }
        "setSetting" => {
            let key = s("key").unwrap_or("");
            if let (Some(ty), Some(v)) = (setting_type(key), args.get("value")) {
                if !type_ok(v, ty) {
                    return Err(CmdError::invalid(format!(
                        "The value of \"{}\" must be {}.",
                        key,
                        ty_name(ty)
                    )));
                }
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    fn parse(line: &str) -> Result<Request, Rejected> {
        parse_request(line)
    }

    #[test]
    fn plain_commands_have_no_id() {
        let r = parse("{\"cmd\":\"toggleSpatial\"}").ok().unwrap();
        assert_eq!(r.cmd, "toggleSpatial");
        assert!(r.id.is_none());
    }

    #[test]
    fn ids_are_echoed_as_given() {
        let r = parse("{\"cmd\":\"recenter\",\"id\":7}").ok().unwrap();
        assert_eq!(r.id, Some(json!(7)));
        let r = parse("{\"cmd\":\"recenter\",\"id\":\"ui-3\"}")
            .ok()
            .unwrap();
        assert_eq!(r.id, Some(json!("ui-3")));
        let r = parse("{\"cmd\":\"recenter\",\"id\":null}").ok().unwrap();
        assert!(r.id.is_none());
    }

    #[test]
    fn bad_ids_are_refused_with_null_id() {
        for line in [
            "{\"cmd\":\"recenter\",\"id\":{}}",
            "{\"cmd\":\"recenter\",\"id\":[1]}",
            "{\"cmd\":\"recenter\",\"id\":\"\"}",
            "{\"cmd\":\"recenter\",\"id\":true}",
        ] {
            let e = parse(line).err().unwrap();
            assert_eq!(e.id, Some(Value::Null), "{}", line);
            assert_eq!(e.error.code, Code::InvalidArgument);
        }
        let long = format!(
            "{{\"cmd\":\"recenter\",\"id\":\"{}\"}}",
            "x".repeat(MAX_ID_CHARS + 1)
        );
        assert_eq!(
            parse(&long).err().unwrap().error.code,
            Code::InvalidArgument
        );
    }

    #[test]
    fn select_output_keeps_its_legacy_device_id() {
        let r = parse("{\"cmd\":\"selectOutput\",\"id\":\"{0.0.0.0}.{abc}\"}")
            .ok()
            .unwrap();
        assert!(r.id.is_none());
        assert_eq!(r.args.str("id").as_deref(), Some("{0.0.0.0}.{abc}"));
        let r = parse("{\"cmd\":\"selectSource\",\"deviceId\":\"dev\",\"id\":12}")
            .ok()
            .unwrap();
        assert_eq!(r.id, Some(json!(12)));
        assert_eq!(r.args.str("id").as_deref(), Some("dev"));
    }

    #[test]
    fn malformed_lines_get_codes() {
        assert_eq!(parse("{not json").err().unwrap().error.code, Code::BadJson);
        assert_eq!(parse("[1,2]").err().unwrap().error.code, Code::NotObject);
        assert_eq!(
            parse("\"hello\"").err().unwrap().error.code,
            Code::NotObject
        );
        let deep = format!(
            "{{\"cmd\":\"x\",\"a\":{}{}}}",
            "[".repeat(40),
            "]".repeat(40)
        );
        assert_eq!(parse(&deep).err().unwrap().error.code, Code::TooDeep);
        let big = format!("{{\"cmd\":\"x\",\"a\":\"{}\"}}", "y".repeat(MAX_LINE_BYTES));
        assert_eq!(parse(&big).err().unwrap().error.code, Code::LineTooLong);
        let e = parse("{\"id\":5}").err().unwrap();
        assert_eq!(e.error.code, Code::InvalidArgument);
        assert_eq!(e.id, Some(json!(5)));
        assert_eq!(
            parse("{\"cmd\":5}").err().unwrap().error.code,
            Code::InvalidArgument
        );
    }

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn argument_types_are_checked() {
        assert!(check_args("setSpatial", &args(json!({"on": true}))).is_ok());
        assert!(check_args("setSpatial", &args(json!({}))).is_err());
        assert!(check_args("setSpatial", &args(json!({"on": "yes"}))).is_err());
        assert!(check_args("hp.eqBands", &args(json!({"steps": [1, 2, 3]}))).is_ok());
        assert!(check_args("hp.eqBands", &args(json!({"steps": [1, "a"]}))).is_err());
        assert!(check_args("hp.eqBands", &args(json!({"steps": vec![0; 65]}))).is_err());
        assert!(check_args(
            "hp.noise",
            &args(json!({"mode": "ambient", "ambientLevel": 5}))
        )
        .is_ok());
        assert!(check_args("hp.noise", &args(json!({"mode": "loud"}))).is_err());
        assert!(check_args("hp.switch", &args(json!({"slot": 209}))).is_err());
        assert!(check_args("hp.listeningMode", &args(json!({"mode": "cinema"}))).is_ok());
        assert!(check_args("hp.listeningMode", &args(json!({"mode": "game"}))).is_err());
        // hrtf commands name the profile "profileId" so a numeric request id does not clash
        assert!(check_args(
            "hrtf.export",
            &args(json!({"id": 5, "profileId": "mit-kemar", "path": "C:\\k.hrir"}))
        )
        .is_ok());
        assert!(check_args(
            "hrtf.remove",
            &args(json!({"id": 6, "profileId": "user-x"}))
        )
        .is_ok());
        assert!(check_args(
            "hrtf.export",
            &args(json!({"profileId": 3, "path": "C:\\k.hrir"}))
        )
        .is_err());
        assert!(check_args("selectOutput", &args(json!({"id": "dev"}))).is_ok());
        assert!(check_args("selectOutput", &args(json!({"id": 3}))).is_err());
        assert!(check_args(
            "profile.create",
            &args(json!({"name": "A", "from": "default"}))
        )
        .is_ok());
        assert!(check_args(
            "profile.create",
            &args(json!({"name": "A", "from": "somewhere"}))
        )
        .is_err());
        assert!(check_args("profile.export", &args(json!({"name": "A"}))).is_err());
        let huge = "z".repeat(MAX_STRING_ARG + 1);
        assert!(check_args("profile.apply", &args(json!({"name": huge}))).is_err());
    }

    #[test]
    fn device_and_calibration_arguments_are_checked() {
        assert!(check_args("devices.select", &args(json!({"deviceId": "auto"}))).is_ok());
        assert!(check_args("devices.select", &args(json!({}))).is_err());
        assert!(check_args(
            "devices.setBatteryAlerts",
            &args(json!({"thresholds": [20, 10]}))
        )
        .is_ok());
        assert!(check_args("devices.setBatteryAlerts", &args(json!({"enabled": "yes"}))).is_err());
        assert!(check_args("devices.savePreset", &args(json!({}))).is_err());
        assert!(check_args(
            "calib.answer",
            &args(json!({"trial": 0, "azimuth": 30, "elevation": 0}))
        )
        .is_ok());
        assert!(check_args("calib.answer", &args(json!({"trial": 0, "azimuth": 30}))).is_err());
        assert!(check_args(
            "calib.answer",
            &args(json!({"trial": 0, "azimuth": 30, "elevation": 0, "distanceBin": "middle"}))
        )
        .is_err());
        assert!(check_args(
            "calib.apply",
            &args(json!({"profile": "mit-kemar", "runId": "x"}))
        )
        .is_ok());
        assert!(capabilities().contains(&"calibration.listeningTest"));
    }

    #[test]
    fn setting_values_are_checked_for_known_keys_only() {
        assert!(check_args(
            "setSetting",
            &args(json!({"key": "tracking", "value": false}))
        )
        .is_ok());
        assert!(check_args("setSetting", &args(json!({"key": "tracking", "value": 3}))).is_err());
        assert!(check_args(
            "setSetting",
            &args(json!({"key": "roomPercent", "value": 20}))
        )
        .is_ok());
        assert!(check_args(
            "setSetting",
            &args(json!({"key": "roomPercent", "value": "20"}))
        )
        .is_err());
        assert!(check_args(
            "setSetting",
            &args(json!({"key": "earProfile", "value": "mit-kemar"}))
        )
        .is_ok());
        assert!(check_args(
            "setSetting",
            &args(json!({"key": "someNewKey", "value": 1}))
        )
        .is_ok());
        assert!(check_args(
            "setSetting",
            &args(json!({"key": "tracking", "value": [1]}))
        )
        .is_err());
    }

    #[test]
    fn unknown_commands_are_not_in_the_table() {
        assert!(!is_known("launchMissiles"));
        assert!(is_known("hp.volume"));
        assert!(is_known("profile.list"));
        assert!(is_known("devices.select"));
        assert!(is_known("calib.answer"));
        assert!(check_args("launchMissiles", &Map::new()).is_ok());
    }

    #[test]
    fn markers_are_taken_once() {
        assert!(!take_unknown_command());
        mark_unknown_command();
        assert!(take_unknown_command());
        assert!(!take_unknown_command());
        assert!(take_rejected().is_none());
        mark_rejected("unknown setting: x".into());
        assert_eq!(take_rejected().as_deref(), Some("unknown setting: x"));
        assert!(take_rejected().is_none());
        mark_failed("boom".into());
        assert_eq!(take_failed().as_deref(), Some("boom"));
        assert!(take_failed().is_none());
    }

    static SENT: StdMutex<Vec<(String, Value)>> = StdMutex::new(Vec::new());
    fn capture(kind: &str, data: Value) {
        SENT.lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((kind.to_string(), data));
    }

    #[test]
    fn responder_replies_exactly_once() {
        // Only this test uses the capture sink, so parallel tests never share it.
        SENT.lock().unwrap().clear();
        Responder::with_sink(Some(json!(1)), capture).ok(json!({"a": 1}));
        Responder::with_sink(Some(json!("x")), capture).err(CmdError::new(Code::NotFound, "nope"));
        drop(Responder::with_sink(Some(json!(3)), capture));
        Responder::with_sink(None, capture).ok(json!({}));
        drop(Responder::with_sink(None, capture));
        let sent = SENT.lock().unwrap().clone();
        assert_eq!(sent.len(), 3);
        assert!(sent.iter().all(|(k, _)| k == "reply"));
        assert_eq!(sent[0].1, json!({"id": 1, "ok": true, "result": {"a": 1}}));
        assert_eq!(
            sent[1].1,
            json!({"id": "x", "ok": false, "error": {"code": "not_found", "message": "nope"}})
        );
        assert_eq!(sent[2].1["id"], json!(3));
        assert_eq!(sent[2].1["ok"], json!(false));
        assert_eq!(sent[2].1["error"]["code"], json!("internal"));
    }

    #[test]
    fn capped_reader_skips_long_lines_without_storing_them() {
        let long = "a".repeat(100);
        let input = format!("{{\"cmd\":\"x\"}}\r\n{}\nok\npartial", long);
        let mut reader = std::io::BufReader::with_capacity(8, input.as_bytes());
        let mut buf = Vec::new();
        let mut lines = Vec::new();
        loop {
            match read_line_capped(&mut reader, 20, &mut buf).unwrap() {
                Line::Eof => break,
                Line::Text(t) => lines.push(t),
                Line::TooLong(n) => {
                    assert!(buf.capacity() <= 64, "the long line must not be buffered");
                    lines.push(format!("<too long {}>", n));
                }
                Line::NotUtf8 => lines.push("<bad utf8>".into()),
            }
        }
        assert_eq!(
            lines,
            vec![
                "{\"cmd\":\"x\"}".to_string(),
                "<too long 100>".into(),
                "ok".into(),
                "partial".into()
            ]
        );
        let mut bad = std::io::BufReader::new(&[0xffu8, 0xfe, b'\n'][..]);
        assert!(matches!(
            read_line_capped(&mut bad, 20, &mut buf).unwrap(),
            Line::NotUtf8
        ));
    }

    #[test]
    fn health_reports_measured_counters() {
        mark_started();
        let h = health("rust", 3);
        assert_eq!(h["engine"], json!("rust"));
        assert_eq!(h["protocol"], json!(2));
        assert_eq!(h["pendingCommands"], json!(3));
        assert!(h["uptimeSec"].is_u64());
    }

    #[test]
    fn capabilities_name_the_v2_features() {
        let c = capabilities();
        for f in [
            "protocol.ids",
            "settings.schema",
            "profiles",
            "hrtf.sofaImport",
            "output.switchBack",
        ] {
            assert!(c.contains(&f));
        }
        assert!(is_known("output.switchBack") && is_known("output.keep"));
    }
}

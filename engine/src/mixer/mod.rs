//! Per-application mixer and routing (docs/app-mixer.md).
//!
//! - Session monitoring and control: every app's audio session on every active playback
//!   device, with its state, peak, volume and mute, read from and set through Windows'
//!   documented session interfaces (sessions.rs). Solo mutes the other sessions and
//!   undoes exactly what it changed, also after a crash (the changes are saved first).
//! - App groups, rules and per-app choices, saved in settings.json "Mixer" (config.rs).
//! - Experimental: an app can be captured on its own with Windows' process loopback
//!   (process_loopback.rs, build 20348 and later) and played at a position of its own on
//!   top of the main mix by the measured renderer (sources.rs). The main capture of the
//!   virtual device is not changed; see the doc for why and for the limits.
//!
//! Runs on the command thread: `handle` for `mixer.*` commands, `tick` five times a
//! second. Scans happen only while the mixer page is subscribed, a solo is on, or an app
//! is being (or is set to be) captured separately during live audio.

pub mod config;
pub mod model;
pub mod process_loopback;
pub mod sessions;
pub mod sources;

use crate::dsp::RenderSettings;
use crate::service::protocol::{emit, Args, CmdError, Code};
use config::{
    check_exe, check_name, clamp_distance, clamp_elevation, clamp_gain, clamp_width, wrap_azimuth,
    GroupConfig, MixerConfig, RestoreEntry,
};
use model::{
    group_apps, routing_status, solo_targets, AppEntry, SeparateState, SessionInfo, SessionState,
    Subscription,
};
use process_loopback::{CaptureState, ProcessCapture};
use serde_json::{json, Value};
use sources::{AppSources, SourcePlace, MAX_SOURCES};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// Every command of the group, for the router in app.rs.
pub const COMMANDS: &[&str] = &[
    "mixer.list",
    "mixer.subscribe",
    "mixer.setVolume",
    "mixer.setMute",
    "mixer.setSolo",
    "mixer.setApp",
    "mixer.setGroup",
    "mixer.removeGroup",
    "mixer.setRule",
];

/// How long a failed capture waits before it is tried again.
const RETRY_AFTER: Duration = Duration::from_secs(30);

/// Whether this PC can capture one app on its own (checked once), and why not.
pub fn process_loopback() -> &'static (Option<u32>, Result<(), String>) {
    static SUPPORT: OnceLock<(Option<u32>, Result<(), String>)> = OnceLock::new();
    SUPPORT.get_or_init(|| {
        let build = sessions::windows_build();
        (
            build,
            sessions::process_loopback_support(build, cfg!(windows)),
        )
    })
}

pub fn process_loopback_supported() -> bool {
    process_loopback().1.is_ok()
}

/// What the mixer needs from the rest of the app.
pub struct Context<'a> {
    /// The capture (virtual) device: id and name.
    pub capture: Option<(&'a str, &'a str)>,
    /// The headphones: id and name.
    pub headphones: Option<(&'a str, &'a str)>,
    /// Every active playback device the app knows (for the event's `outputs`).
    pub outputs: &'a [crate::wasapi::DeviceInfo],
    /// Live spatial audio is running (not the test sound).
    pub live: bool,
    /// The engine's session counter.
    pub session: u64,
    /// The main mix's renderer settings (room amount and tone match are followed).
    pub main: &'a RenderSettings,
}

#[derive(Default)]
pub struct Outcome {
    pub result: Value,
    /// The mixer settings changed and should be saved.
    pub save: bool,
    /// Restart the running session once, so it is built with the app-source bank.
    pub restart: bool,
}

pub struct Mixer {
    sources: Arc<AppSources>,
    scanner: Box<dyn sessions::Backend>,
    sessions: Vec<SessionInfo>,
    scanned_at: Option<Instant>,
    sub: Subscription,
    solo: Option<u32>,
    captures: Vec<Option<ProcessCapture>>,
    /// Captures asked to stop whose thread has not ended yet; their slots stay taken.
    lingering: Vec<ProcessCapture>,
    failures: HashMap<u32, (String, Instant)>,
    placed: Vec<Option<SourcePlace>>,
    own_pid: u32,
    restart_asked_for: Option<u64>,
    /// Session keys seen so far, and those the last scan saw for the first time.
    seen: std::collections::HashSet<String>,
    fresh: Vec<String>,
    /// Automatic profile switching needs to know which apps are playing (see
    /// service/auto_profiles.rs): keep scanning at the background rate.
    auto_watch: bool,
}

fn wants_any(cfg: &MixerConfig) -> bool {
    cfg.apps.iter().any(|a| a.spatialise == Some(true)) || cfg.groups.iter().any(|g| g.spatialise)
}

fn place_of(cfg: &MixerConfig, exe: &str) -> SourcePlace {
    let p = cfg.placement(exe);
    SourcePlace {
        azimuth: p.azimuth,
        elevation: p.elevation,
        distance: p.distance,
        gain_db: p.gain_db,
        width: p.width,
        mute: p.mute,
    }
}

fn invalid(msg: impl Into<String>) -> CmdError {
    CmdError::invalid(msg)
}

/// An optional number argument: Ok(None) when absent, Ok(Some(None)) when null (clear the
/// override), Ok(Some(Some(v))) for a finite number.
fn opt_num(a: &Args, key: &str) -> Result<Option<Option<f64>>, CmdError> {
    match a.0.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v) => v
            .as_f64()
            .filter(|x| x.is_finite())
            .map(|x| Some(Some(x)))
            .ok_or_else(|| invalid(format!("\"{}\" must be a number or null.", key))),
    }
}

impl Mixer {
    pub fn new(sources: Arc<AppSources>, cfg: &MixerConfig) -> Mixer {
        Self::with_backend(sources, cfg, Box::new(sessions::Scanner::new()))
    }

    pub fn with_backend(
        sources: Arc<AppSources>,
        cfg: &MixerConfig,
        scanner: Box<dyn sessions::Backend>,
    ) -> Mixer {
        sources.set_wanted(process_loopback_supported() && wants_any(cfg));
        Mixer {
            sources,
            scanner,
            sessions: Vec::new(),
            scanned_at: None,
            sub: Subscription::default(),
            solo: None,
            captures: (0..MAX_SOURCES).map(|_| None).collect(),
            lingering: Vec::new(),
            failures: HashMap::new(),
            placed: vec![None; MAX_SOURCES],
            own_pid: std::process::id(),
            restart_asked_for: None,
            seen: Default::default(),
            fresh: Vec::new(),
            auto_watch: false,
        }
    }

    fn rescan(&mut self, ctx: &Context) {
        self.sessions = self.scanner.scan(
            ctx.capture.map(|c| c.0),
            ctx.headphones.map(|h| h.0),
            self.own_pid,
        );
        self.scanned_at = Some(Instant::now());
        self.fresh = self
            .sessions
            .iter()
            .filter(|s| !self.seen.contains(&s.key))
            .map(|s| s.key.clone())
            .collect();
        self.seen.extend(self.fresh.iter().cloned());
    }

    fn apps(&self) -> Vec<AppEntry> {
        group_apps(&self.sessions)
    }

    /// Keep scanning sessions (every two seconds) for automatic profile switching.
    pub fn set_auto_watch(&mut self, on: bool) {
        self.auto_watch = on;
    }

    /// Scans now unless the last scan is under a second old, so a list of apps shown on
    /// request is current.
    pub fn scan_if_stale(&mut self, ctx: &Context) {
        if self
            .scanned_at
            .map(|t| t.elapsed() >= Duration::from_secs(1))
            .unwrap_or(true)
        {
            self.rescan(ctx);
        }
    }

    /// The executables (file names without ".exe") of other apps whose audio session is
    /// Active in the last scan: what automatic profile switching calls "playing". Windows
    /// marks a session Active while its stream runs, which is not the same as audible.
    pub fn active_apps(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for s in &self.sessions {
            if s.state == SessionState::Active
                && !s.own
                && !s.system
                && !s.exe.is_empty()
                && !out.iter().any(|x| x.eq_ignore_ascii_case(&s.exe))
            {
                out.push(s.exe.clone());
            }
        }
        out
    }

    /// Every other app with an audio session in the last scan, once per executable:
    /// (executable file name, display name, whether a session is Active).
    pub fn seen_apps(&self) -> Vec<(String, String, bool)> {
        let mut out: Vec<(String, String, bool)> = Vec::new();
        for s in &self.sessions {
            if s.own || s.system || s.exe.is_empty() || s.state == SessionState::Expired {
                continue;
            }
            let exe = format!("{}.exe", s.exe);
            let active = s.state == SessionState::Active;
            match out.iter_mut().find(|x| x.0.eq_ignore_ascii_case(&exe)) {
                Some(x) => {
                    x.2 |= active;
                    if x.1.is_empty() {
                        x.1 = s.display_name.clone();
                    }
                }
                None => out.push((exe, s.display_name.clone(), active)),
            }
        }
        out.sort_by_key(|x| x.0.to_lowercase());
        out
    }

    fn can_separate(app: &AppEntry) -> bool {
        app.pid != 0 && !app.own && !app.system && !app.exe.is_empty()
    }

    /// The apps that should be captured on their own now: (pid, exe).
    fn desired(&self, cfg: &MixerConfig) -> Vec<(u32, String)> {
        if !process_loopback_supported() {
            return Vec::new();
        }
        self.apps()
            .into_iter()
            .filter(|a| Self::can_separate(a) && cfg.placement(&a.exe).spatialise)
            .map(|a| (a.pid, a.exe))
            .collect()
    }

    fn capture_of(&self, pid: u32) -> Option<&ProcessCapture> {
        self.captures.iter().flatten().find(|c| c.pid == pid)
    }

    fn separate_state(&self, app: &AppEntry, cfg: &MixerConfig, ctx: &Context) -> SeparateState {
        if !Self::can_separate(app) || !cfg.placement(&app.exe).spatialise {
            return SeparateState::Off;
        }
        if let Err(why) = &process_loopback().1 {
            return SeparateState::Unsupported(why.clone());
        }
        if let Some(c) = self.capture_of(app.pid) {
            return match c.state() {
                CaptureState::Starting => SeparateState::Starting,
                CaptureState::Running => SeparateState::Running,
                CaptureState::Failed(e) => SeparateState::Failed(e),
                CaptureState::Stopped => {
                    SeparateState::Waiting("The separate capture stopped.".into())
                }
            };
        }
        if let Some((e, _)) = self.failures.get(&app.pid) {
            return SeparateState::Failed(format!("{} (tried again shortly)", e));
        }
        if !ctx.live {
            return SeparateState::Waiting(
                "Turn spatial audio on to hear this app at its own position.".into(),
            );
        }
        if self.sources.session_rate() == 0 {
            return SeparateState::Waiting(
                "Spatial audio restarts once to make room for apps of their own.".into(),
            );
        }
        SeparateState::Waiting(format!(
            "At most {} apps can be spatialised separately at once.",
            MAX_SOURCES
        ))
    }

    /// Starts and stops separate captures to match the settings and the sessions. Returns
    /// true when the running session should restart once to get an app-source bank.
    fn reconcile(&mut self, cfg: &MixerConfig, ctx: &Context) -> bool {
        let now = Instant::now();
        self.sources
            .set_wanted(process_loopback_supported() && wants_any(cfg));
        let rate = self.sources.session_rate();
        let desired = self.desired(cfg);
        self.failures
            .retain(|_, (_, at)| now.duration_since(*at) < RETRY_AFTER);
        for slot in 0..MAX_SOURCES {
            let Some(c) = &self.captures[slot] else {
                continue;
            };
            let state = c.state();
            if let CaptureState::Failed(e) = &state {
                self.failures.insert(c.pid, (e.clone(), now));
            }
            let keep = ctx.live
                && rate > 0
                && c.rate == rate
                && desired.iter().any(|(p, _)| *p == c.pid)
                && matches!(state, CaptureState::Starting | CaptureState::Running);
            if !keep {
                if let Some(mut c) = self.captures[slot].take() {
                    c.stop();
                    if !c.finished() {
                        self.lingering.push(c);
                    }
                }
                self.placed[slot] = None;
            }
        }
        self.lingering.retain(|c| !c.finished());
        if ctx.live && rate > 0 {
            for (pid, exe) in &desired {
                if self.capture_of(*pid).is_some() || self.failures.contains_key(pid) {
                    continue;
                }
                let free = (0..MAX_SOURCES).find(|&s| {
                    self.captures[s].is_none() && !self.lingering.iter().any(|c| c.slot == s)
                });
                let Some(slot) = free else { break };
                let place = place_of(cfg, exe);
                self.sources.slots[slot].place(&place);
                self.sources.slots[slot].follow(ctx.main);
                self.placed[slot] = Some(place);
                self.captures[slot] = Some(ProcessCapture::start(
                    *pid,
                    self.sources.clone(),
                    slot,
                    rate,
                ));
            }
        }
        // Positions follow the settings while captures run.
        for slot in 0..MAX_SOURCES {
            let Some(c) = &self.captures[slot] else {
                continue;
            };
            let Some(exe) = desired
                .iter()
                .find(|(p, _)| *p == c.pid)
                .map(|(_, e)| e.clone())
            else {
                continue;
            };
            let place = place_of(cfg, &exe);
            if self.placed[slot] != Some(place) {
                self.sources.slots[slot].place(&place);
                self.placed[slot] = Some(place);
            }
        }
        if ctx.live
            && rate == 0
            && !desired.is_empty()
            && self.sources.wanted()
            && self.restart_asked_for != Some(ctx.session)
        {
            self.restart_asked_for = Some(ctx.session);
            return true;
        }
        false
    }

    // ------------------------------------------------------------------- solo

    fn solo_keys(cfg: &MixerConfig) -> Vec<String> {
        cfg.restore.iter().map(|r| r.session.clone()).collect()
    }

    /// Mutes every other session (recording each first, so the change can be undone).
    fn solo_mute_others(&mut self, pid: u32, cfg: &mut MixerConfig) -> (usize, Vec<String>) {
        let already = Self::solo_keys(cfg);
        let targets: Vec<SessionInfo> = solo_targets(&self.sessions, pid, &already)
            .into_iter()
            .cloned()
            .collect();
        let mut muted = 0;
        let mut errors = Vec::new();
        for s in targets {
            if cfg.restore.len() >= config::MAX_RESTORE {
                errors.push("too many sessions to solo".to_string());
                break;
            }
            cfg.restore.push(RestoreEntry {
                session: s.key.clone(),
                pid: s.pid,
                exe: s.exe.clone(),
                was_muted: false,
            });
            match self.scanner.set_mute(&s.key, true) {
                Ok(()) => muted += 1,
                Err(e) => {
                    cfg.restore.retain(|r| r.session != s.key);
                    errors.push(e);
                }
            }
        }
        (muted, errors)
    }

    /// Undoes what solos muted, for the sessions present now. An entry whose session is
    /// gone stays, and is matched by executable only against a session that appeared
    /// since the last scan and is already muted: what Windows brings back when it
    /// remembered the mute (or what is left after a crash), never a mute the user made
    /// on a session that was already there.
    fn restore_pending(&mut self, cfg: &mut MixerConfig) -> bool {
        if cfg.restore.is_empty() {
            return false;
        }
        let before = cfg.restore.len();
        let mut keep = Vec::new();
        for r in cfg.restore.drain(..) {
            let found = self
                .sessions
                .iter()
                .find(|s| s.key == r.session && s.state != SessionState::Expired)
                .cloned()
                .or_else(|| {
                    self.sessions
                        .iter()
                        .find(|s| {
                            !r.exe.is_empty()
                                && self.fresh.contains(&s.key)
                                && s.exe.eq_ignore_ascii_case(&r.exe)
                                && s.muted == Some(true)
                                && s.state != SessionState::Expired
                        })
                        .cloned()
                });
            match found {
                Some(s) => {
                    if !r.was_muted && s.muted == Some(true) {
                        if let Err(e) = self.scanner.set_mute(&s.key, false) {
                            crate::service::protocol::log(&format!(
                                "mixer: could not undo a solo mute: {}",
                                e
                            ));
                        }
                    }
                }
                None => keep.push(r),
            }
        }
        cfg.restore = keep;
        cfg.restore.len() != before
    }

    fn solo_off(&mut self, cfg: &mut MixerConfig) -> bool {
        self.solo = None;
        let changed = self.restore_pending(cfg);
        self.scanner.refresh(&mut self.sessions);
        changed
    }

    /// While a solo is on: new sessions are muted too; a soloed app that went away ends
    /// the solo.
    fn solo_follow(&mut self, cfg: &mut MixerConfig) -> bool {
        let Some(pid) = self.solo else {
            return self.restore_pending(cfg);
        };
        if !self
            .sessions
            .iter()
            .any(|s| s.pid == pid && s.state != SessionState::Expired)
        {
            return self.solo_off(cfg);
        }
        let (n, _) = self.solo_mute_others(pid, cfg);
        n > 0
    }

    // --------------------------------------------------------------- commands

    /// Runs one `mixer.*` command.
    pub fn handle(
        &mut self,
        a: &Args,
        cfg: &mut MixerConfig,
        ctx: &Context,
    ) -> Result<Outcome, CmdError> {
        let cmd = a.cmd();
        let mut out = Outcome::default();
        match cmd.as_str() {
            "mixer.list" => {
                self.rescan(ctx);
                out.result = self.state_json(cfg, ctx);
                emit("mixer", out.result.clone());
                return Ok(out);
            }
            "mixer.subscribe" => {
                let on =
                    a.0.get("on")
                        .and_then(Value::as_bool)
                        .ok_or_else(|| invalid("\"on\" must be true or false."))?;
                let now = Instant::now();
                self.sub.set(now, on);
                if on {
                    self.rescan(ctx);
                    out.restart = self.reconcile(cfg, ctx);
                    let _ = self.sub.take_due(now);
                    emit("mixer", self.state_json(cfg, ctx));
                }
                out.result = json!({ "on": on, "ttlSec": Subscription::TTL.as_secs(), "intervalMs": Subscription::MIN_INTERVAL.as_millis() as u64 });
                return Ok(out);
            }
            "mixer.setVolume" | "mixer.setMute" => {
                let keys = self.targets(a, ctx)?;
                let mut errors = Vec::new();
                if cmd == "mixer.setVolume" {
                    let v = a
                        .num("volume")
                        .and_then(model::clamp_volume)
                        .ok_or_else(|| invalid("\"volume\" must be a number from 0 to 1."))?;
                    for k in &keys {
                        if let Err(e) = self.scanner.set_volume(k, v) {
                            errors.push(e);
                        }
                    }
                } else {
                    let m =
                        a.0.get("mute")
                            .and_then(Value::as_bool)
                            .ok_or_else(|| invalid("\"mute\" must be true or false."))?;
                    for k in &keys {
                        if let Err(e) = self.scanner.set_mute(k, m) {
                            errors.push(e);
                        }
                        // The user's own change wins over a solo's.
                        cfg.restore.retain(|r| &r.session != k);
                        out.save = true;
                    }
                }
                if errors.len() == keys.len() {
                    return Err(CmdError::new(Code::Internal, errors.join("; ")));
                }
                self.scanner.refresh(&mut self.sessions);
                out.result = json!({ "sessions": keys.len() - errors.len(), "errors": errors });
            }
            "mixer.setSolo" => {
                let pid = self
                    .pid_arg(a)?
                    .ok_or_else(|| invalid("\"mixer.setSolo\" needs \"pid\"."))?;
                let on =
                    a.0.get("on")
                        .and_then(Value::as_bool)
                        .ok_or_else(|| invalid("\"on\" must be true or false."))?;
                self.rescan(ctx);
                if on {
                    let app = self
                        .apps()
                        .into_iter()
                        .find(|x| x.pid == pid)
                        .ok_or_else(|| {
                            CmdError::new(Code::NotFound, "That app has no audio session now.")
                        })?;
                    if app.own {
                        return Err(invalid("Soundstage's own output cannot be soloed."));
                    }
                    if self.solo.is_some() && self.solo != Some(pid) {
                        out.save |= self.solo_off(cfg);
                        self.rescan(ctx);
                    }
                    self.solo = Some(pid);
                    let (n, errors) = self.solo_mute_others(pid, cfg);
                    out.save = true;
                    self.scanner.refresh(&mut self.sessions);
                    out.result = json!({ "solo": pid, "muted": n, "errors": errors });
                } else {
                    if self.solo == Some(pid) || self.solo.is_none() {
                        out.save |= self.solo_off(cfg);
                    }
                    out.result = json!({ "solo": self.solo, "pending": cfg.restore.len() });
                }
            }
            "mixer.setApp" => {
                out.result = self.set_app(a, cfg)?;
                out.save = true;
                out.restart = self.reconcile(cfg, ctx);
            }
            "mixer.setGroup" => {
                out.result = set_group(a, cfg)?;
                out.save = true;
                out.restart = self.reconcile(cfg, ctx);
            }
            "mixer.removeGroup" => {
                let name = a.str("name").unwrap_or_default();
                if !cfg.remove_group(name.trim()) {
                    return Err(CmdError::new(
                        Code::NotFound,
                        format!("There is no group called \"{}\".", name),
                    ));
                }
                out.result = json!({ "name": name.trim() });
                out.save = true;
                out.restart = self.reconcile(cfg, ctx);
            }
            "mixer.setRule" => {
                let exe = check_exe(&a.str("exe").unwrap_or_default()).map_err(invalid)?;
                let group = a.str("group").unwrap_or_default();
                let key = config::exe_key(&exe);
                cfg.rules.retain(|r| config::exe_key(&r.exe) != key);
                if !group.trim().is_empty() {
                    let g = cfg
                        .group(group.trim())
                        .map(|g| g.name.clone())
                        .ok_or_else(|| {
                            invalid(format!("There is no group called \"{}\".", group.trim()))
                        })?;
                    if cfg.rules.len() >= config::MAX_RULES {
                        return Err(invalid(format!(
                            "At most {} rules can be kept.",
                            config::MAX_RULES
                        )));
                    }
                    cfg.rules.push(config::RuleConfig {
                        exe: exe.clone(),
                        group: g,
                    });
                }
                cfg.sanitize();
                out.result =
                    json!({ "exe": exe, "group": cfg.group_of(&exe).map(|g| g.name.clone()) });
                out.save = true;
                out.restart = self.reconcile(cfg, ctx);
            }
            other => {
                return Err(CmdError::new(
                    Code::UnknownCommand,
                    format!("unknown command: {}", other),
                ))
            }
        }
        if self.sub.active(Instant::now()) {
            let _ = self.sub.take_due(Instant::now());
            emit("mixer", self.state_json(cfg, ctx));
        }
        Ok(out)
    }

    fn pid_arg(&self, a: &Args) -> Result<Option<u32>, CmdError> {
        match a.0.get("pid") {
            None | Some(Value::Null) => Ok(None),
            Some(v) => v
                .as_f64()
                .filter(|x| x.is_finite() && *x >= 0.0 && x.fract() == 0.0 && *x <= u32::MAX as f64)
                .map(|x| Some(x as u32))
                .ok_or_else(|| invalid("\"pid\" must be a process id.")),
        }
    }

    /// The sessions a volume or mute command acts on: one by key, or all of a process's.
    fn targets(&mut self, a: &Args, ctx: &Context) -> Result<Vec<String>, CmdError> {
        if self.sessions.is_empty()
            || self
                .scanned_at
                .map(|t| t.elapsed() > Duration::from_secs(2))
                .unwrap_or(true)
        {
            // Act on what is there now, not on an old scan.
            self.rescan(ctx);
        }
        if let Some(key) = a.str("sessionKey") {
            return if self
                .sessions
                .iter()
                .any(|s| s.key == key && s.state != SessionState::Expired)
            {
                Ok(vec![key])
            } else {
                Err(CmdError::new(
                    Code::NotFound,
                    "That audio session has ended.",
                ))
            };
        }
        let pid = self
            .pid_arg(a)?
            .ok_or_else(|| invalid("Give \"pid\" or \"sessionKey\"."))?;
        let keys: Vec<String> = self
            .sessions
            .iter()
            .filter(|s| s.pid == pid && s.state != SessionState::Expired && s.volume.is_some())
            .map(|s| s.key.clone())
            .collect();
        if keys.is_empty() {
            return Err(CmdError::new(
                Code::NotFound,
                "That app has no audio session with a volume control now.",
            ));
        }
        Ok(keys)
    }

    fn set_app(&mut self, a: &Args, cfg: &mut MixerConfig) -> Result<Value, CmdError> {
        let exe = check_exe(&a.str("exe").unwrap_or_default()).map_err(invalid)?;
        if a.bool_or("reset", false) {
            let key = config::exe_key(&exe);
            cfg.apps.retain(|x| config::exe_key(&x.exe) != key);
            return Ok(json!({ "exe": exe, "reset": true }));
        }
        let spatialise = match a.0.get("spatialise") {
            None => None,
            Some(Value::Null) => Some(None),
            Some(v) => Some(Some(v.as_bool().ok_or_else(|| {
                invalid("\"spatialise\" must be true, false or null.")
            })?)),
        };
        if spatialise == Some(Some(true)) {
            if let Err(why) = &process_loopback().1 {
                crate::service::protocol::log(&format!("mixer: separate capture refused: {}", why));
                return Err(CmdError::new(Code::Unsupported, why.clone()));
            }
        }
        let group = match a.0.get("group") {
            None => None,
            Some(Value::Null) => Some(None),
            Some(Value::String(g)) if g.trim().is_empty() => Some(None),
            Some(Value::String(g)) => Some(Some(
                cfg.group(g.trim()).map(|x| x.name.clone()).ok_or_else(|| {
                    invalid(format!("There is no group called \"{}\".", g.trim()))
                })?,
            )),
            Some(_) => return Err(invalid("\"group\" must be a group name or null.")),
        };
        let (az, el, dist, gain, width) = (
            opt_num(a, "azimuth")?,
            opt_num(a, "elevation")?,
            opt_num(a, "distance")?,
            opt_num(a, "gainDb")?,
            opt_num(a, "width")?,
        );
        let mute = match a.0.get("mute") {
            None => None,
            Some(v) => Some(
                v.as_bool()
                    .ok_or_else(|| invalid("\"mute\" must be true or false."))?,
            ),
        };
        let entry = cfg.app_mut(&exe).map_err(invalid)?;
        if let Some(g) = group {
            entry.group = g;
        }
        if let Some(s) = spatialise {
            entry.spatialise = s;
        }
        if let Some(v) = az {
            entry.azimuth = v.map(wrap_azimuth);
        }
        if let Some(v) = el {
            entry.elevation = v.map(clamp_elevation);
        }
        if let Some(v) = dist {
            entry.distance = v.map(clamp_distance);
        }
        if let Some(v) = gain {
            entry.gain_db = v.map(clamp_gain);
        }
        if let Some(v) = width {
            entry.width = v.map(clamp_width);
        }
        if let Some(m) = mute {
            entry.mute = m;
        }
        cfg.sanitize();
        // A new choice to separate this app is tried at once, not after an old failure.
        let key = config::exe_key(&exe);
        let pids: Vec<u32> = self
            .sessions
            .iter()
            .filter(|s| config::exe_key(&s.exe) == key)
            .map(|s| s.pid)
            .collect();
        self.failures.retain(|p, _| !pids.contains(p));
        Ok(json!({ "exe": exe, "placement": placement_json(cfg, &exe) }))
    }

    // ------------------------------------------------------------------- tick

    /// Five times a second on the command thread. Scans only when something needs it.
    pub fn tick(&mut self, cfg: &mut MixerConfig, ctx: &Context) -> Outcome {
        let now = Instant::now();
        // Settings can change outside the mixer's own commands (a profile was applied).
        self.sources
            .set_wanted(process_loopback_supported() && wants_any(cfg));
        let subscribed = self.sub.active(now);
        let separating = self.captures.iter().any(Option::is_some)
            || !self.lingering.is_empty()
            || (ctx.live && self.sources.wanted());
        let watching = self.solo.is_some()
            || (self.scanned_at.is_none() && !cfg.restore.is_empty())
            || separating
            || self.auto_watch;
        let mut out = Outcome::default();
        if !subscribed && !watching {
            return out;
        }
        let period = if subscribed {
            Duration::from_secs(1)
        } else {
            Duration::from_secs(2)
        };
        if self
            .scanned_at
            .map(|t| now.duration_since(t) >= period)
            .unwrap_or(true)
        {
            self.rescan(ctx);
            out.save |= self.solo_follow(cfg);
            out.restart |= self.reconcile(cfg, ctx);
        } else if subscribed {
            self.scanner.refresh(&mut self.sessions);
        }
        for (slot, c) in self.captures.iter().enumerate() {
            if c.is_some() {
                self.sources.slots[slot].follow(ctx.main);
            }
        }
        if self.sub.take_due(now) {
            emit("mixer", self.state_json(cfg, ctx));
        }
        out
    }

    /// On engine shutdown: undo a solo, stop separate captures.
    pub fn shutdown(&mut self, cfg: &mut MixerConfig) -> bool {
        let changed = if self.solo.is_some() {
            self.solo_off(cfg)
        } else {
            false
        };
        for c in self.captures.iter_mut() {
            if let Some(mut c) = c.take() {
                c.stop();
            }
        }
        self.lingering.clear();
        changed
    }

    // ------------------------------------------------------------------- JSON

    pub fn state_json(&self, cfg: &MixerConfig, ctx: &Context) -> Value {
        let (build, support) = process_loopback();
        let entries = self.apps();
        let apps: Vec<Value> = entries
            .iter()
            .map(|app| self.app_json(app, cfg, ctx))
            .collect();
        let devices: Vec<(&str, &str)> = ctx
            .outputs
            .iter()
            .map(|d| (d.id.as_str(), d.name.as_str()))
            .collect();
        let outputs = model::outputs_json(
            &devices,
            ctx.capture.map(|c| c.0),
            ctx.headphones.map(|h| h.0),
            &entries,
        );
        json!({
            "available": cfg!(windows),
            "reason": if cfg!(windows) { Value::Null } else { json!("Audio sessions can only be listed on Windows.") },
            "apps": apps,
            "solo": self.solo,
            "soloPending": cfg.restore.len(),
            "live": ctx.live,
            "captureDevice": ctx.capture.map(|c| c.1),
            "headphonesDevice": ctx.headphones.map(|h| h.1),
            "outputs": outputs,
            "processLoopback": {
                "supported": support.is_ok(),
                "reason": support.as_ref().err(),
                "build": build,
                "minBuild": sessions::PROCESS_LOOPBACK_MIN_BUILD,
                "maxSources": MAX_SOURCES,
                "inUse": self.captures.iter().flatten().count(),
                "sessionRate": self.sources.session_rate(),
            },
            "config": cfg.to_json(),
            "scannedMsAgo": self.scanned_at.map(|t| t.elapsed().as_millis() as u64),
        })
    }

    fn app_json(&self, app: &AppEntry, cfg: &MixerConfig, ctx: &Context) -> Value {
        let sep = self.separate_state(app, cfg, ctx);
        let (code, message) = routing_status(app, &sep, ctx.live);
        let main = app.main_session();
        let capture = self.capture_of(app.pid);
        let slot_info = capture.map(|c| {
            let s = &self.sources.slots[c.slot];
            let (pin, pout) = s.take_peaks();
            json!({
                "slot": c.slot,
                "rate": c.rate,
                "capturePeak": pin,
                "mixPeak": pout,
                "underruns": s.fifo.underruns.load(std::sync::atomic::Ordering::Relaxed),
                "overflowFrames": s.fifo.overflow_frames.load(std::sync::atomic::Ordering::Relaxed),
                "skippedFrames": s.fifo.skipped_frames.load(std::sync::atomic::Ordering::Relaxed),
                "capturedFrames": s.fifo.written_frames.load(std::sync::atomic::Ordering::Relaxed),
            })
        });
        let (sep_state, sep_msg) = match &sep {
            SeparateState::Off => ("off", None),
            SeparateState::Unsupported(m) => ("unsupported", Some(m.clone())),
            SeparateState::Waiting(m) => ("waiting", Some(m.clone())),
            SeparateState::Starting => ("starting", None),
            SeparateState::Running => ("running", None),
            SeparateState::Failed(m) => ("failed", Some(m.clone())),
        };
        let restore_keys = Self::solo_keys(cfg);
        json!({
            "pid": app.pid,
            "exe": app.exe,
            "name": app.name,
            "icon": app.icon,
            "system": app.system,
            "own": app.own,
            "state": app.state().name(),
            "peak": app.peak(),
            "volume": main.and_then(|s| s.volume),
            "muted": main.and_then(|s| s.muted),
            "sessionKey": main.map(|s| s.key.clone()),
            "sessions": app.sessions.iter().map(|s| s.to_json()).collect::<Vec<_>>(),
            "group": cfg.group_of(&app.exe).map(|g| g.name.clone()),
            "groupOverride": cfg.app(&app.exe).and_then(|a| a.group.clone()),
            "solo": self.solo == Some(app.pid),
            "soloMuted": app.sessions.iter().any(|s| restore_keys.contains(&s.key)),
            "canSolo": !app.own,
            "canSeparate": Self::can_separate(app),
            "routing": { "code": code, "message": message },
            "mainMix": if app.own || app.system { Value::Null } else { model::main_mix(app).to_json() },
            "separate": { "enabled": Self::can_separate(app) && cfg.placement(&app.exe).spatialise, "state": sep_state, "message": sep_msg, "stream": slot_info },
            "placement": placement_json(cfg, &app.exe),
        })
    }
}

fn placement_json(cfg: &MixerConfig, exe: &str) -> Value {
    let p = cfg.placement(exe);
    json!({
        "group": p.group, "spatialise": p.spatialise, "azimuth": p.azimuth, "elevation": p.elevation,
        "distance": p.distance, "gainDb": p.gain_db, "width": p.width, "mute": p.mute,
    })
}

/// Creates or changes a group (`newName` renames it, and the rules and app choices that
/// point at it follow).
fn set_group(a: &Args, cfg: &mut MixerConfig) -> Result<Value, CmdError> {
    let name = check_name(&a.str("name").unwrap_or_default()).map_err(invalid)?;
    let new_name = match a.str("newName") {
        Some(n) => Some(check_name(&n).map_err(invalid)?),
        None => None,
    };
    let num = |k: &str| -> Result<Option<f64>, CmdError> {
        match opt_num(a, k)? {
            Some(Some(v)) => Ok(Some(v)),
            Some(None) => Err(invalid(format!("\"{}\" cannot be null for a group.", k))),
            None => Ok(None),
        }
    };
    let (az, el, dist, gain, width) = (
        num("azimuth")?,
        num("elevation")?,
        num("distance")?,
        num("gainDb")?,
        num("width")?,
    );
    let spatialise = match a.0.get("spatialise") {
        None => None,
        Some(v) => Some(
            v.as_bool()
                .ok_or_else(|| invalid("\"spatialise\" must be true or false."))?,
        ),
    };
    if spatialise == Some(true) {
        if let Err(why) = &process_loopback().1 {
            return Err(CmdError::new(Code::Unsupported, why.clone()));
        }
    }
    let index = match cfg
        .groups
        .iter()
        .position(|g| g.name.eq_ignore_ascii_case(&name))
    {
        Some(i) => i,
        None => {
            if cfg.groups.len() >= config::MAX_GROUPS {
                return Err(invalid(format!(
                    "At most {} groups can be kept.",
                    config::MAX_GROUPS
                )));
            }
            cfg.groups.push(GroupConfig {
                name: name.clone(),
                ..Default::default()
            });
            cfg.groups.len() - 1
        }
    };
    if let Some(n) = &new_name {
        if !n.eq_ignore_ascii_case(&cfg.groups[index].name) && cfg.group(n).is_some() {
            return Err(CmdError::new(
                Code::AlreadyExists,
                format!("There is already a group called \"{}\".", n),
            ));
        }
        let old = cfg.groups[index].name.clone();
        for r in cfg
            .rules
            .iter_mut()
            .filter(|r| r.group.eq_ignore_ascii_case(&old))
        {
            r.group = n.clone();
        }
        for x in cfg.apps.iter_mut().filter(|x| {
            x.group
                .as_deref()
                .map(|g| g.eq_ignore_ascii_case(&old))
                .unwrap_or(false)
        }) {
            x.group = Some(n.clone());
        }
        cfg.groups[index].name = n.clone();
    }
    let g = &mut cfg.groups[index];
    if let Some(v) = az {
        g.azimuth = v;
    }
    if let Some(v) = el {
        g.elevation = v;
    }
    if let Some(v) = dist {
        g.distance = v;
    }
    if let Some(v) = gain {
        g.gain_db = v;
    }
    if let Some(v) = width {
        g.width = v;
    }
    if let Some(s) = spatialise {
        g.spatialise = s;
    }
    let final_name = g.name.clone();
    cfg.sanitize();
    Ok(cfg
        .group(&final_name)
        .map(GroupConfig::to_json)
        .unwrap_or(Value::Null))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: Value) -> Args {
        Args(v)
    }

    fn ctx(main: &RenderSettings) -> Context<'_> {
        Context {
            capture: Some(("cap", "Speakers (Virtual Audio Driver)")),
            headphones: Some(("hp", "WH-1000XM5")),
            outputs: &[],
            live: false,
            session: 1,
            main,
        }
    }

    #[test]
    fn groups_and_rules_are_edited_and_validated() {
        let main = RenderSettings::default();
        let c = ctx(&main);
        let mut m = Mixer::new(Arc::new(AppSources::default()), &MixerConfig::default());
        let mut cfg = MixerConfig::default();
        let out = m.handle(&args(json!({"cmd": "mixer.setGroup", "name": "Calls", "azimuth": -30, "elevation": 15, "distance": 1.2, "gainDb": -3, "width": 10})), &mut cfg, &c).unwrap();
        assert!(out.save);
        assert_eq!(out.result["name"], "Calls");
        assert_eq!(cfg.group("calls").unwrap().azimuth, -30.0);
        m.handle(
            &args(json!({"cmd": "mixer.setRule", "exe": "Zoom.exe", "group": "calls"})),
            &mut cfg,
            &c,
        )
        .unwrap();
        assert_eq!(
            cfg.group_of("zoom").map(|g| g.name.as_str()),
            Some("Calls"),
            "a rule replaces the default one"
        );
        assert!(m
            .handle(
                &args(json!({"cmd": "mixer.setRule", "exe": "x.exe", "group": "Nope"})),
                &mut cfg,
                &c
            )
            .is_err());
        // Renaming moves the rules along.
        m.handle(
            &args(json!({"cmd": "mixer.setGroup", "name": "Calls", "newName": "Voice"})),
            &mut cfg,
            &c,
        )
        .unwrap();
        assert_eq!(cfg.group_of("zoom").map(|g| g.name.as_str()), Some("Voice"));
        let e = m
            .handle(
                &args(json!({"cmd": "mixer.setGroup", "name": "Voice", "newName": "music"})),
                &mut cfg,
                &c,
            )
            .err()
            .unwrap();
        assert_eq!(e.code, Code::AlreadyExists);
        // Removing a rule.
        m.handle(
            &args(json!({"cmd": "mixer.setRule", "exe": "zoom", "group": ""})),
            &mut cfg,
            &c,
        )
        .unwrap();
        assert!(cfg.group_of("zoom").is_none());
        let e = m
            .handle(
                &args(json!({"cmd": "mixer.removeGroup", "name": "missing"})),
                &mut cfg,
                &c,
            )
            .err()
            .unwrap();
        assert_eq!(e.code, Code::NotFound);
        m.handle(
            &args(json!({"cmd": "mixer.removeGroup", "name": "voice"})),
            &mut cfg,
            &c,
        )
        .unwrap();
        assert!(cfg.group("Voice").is_none());
        assert!(m
            .handle(
                &args(json!({"cmd": "mixer.setGroup", "name": ""})),
                &mut cfg,
                &c
            )
            .is_err());
        assert!(m
            .handle(
                &args(json!({"cmd": "mixer.setGroup", "name": "X", "azimuth": null})),
                &mut cfg,
                &c
            )
            .is_err());
    }

    #[test]
    fn app_choices_are_saved_and_cleared() {
        let main = RenderSettings::default();
        let c = ctx(&main);
        let mut m = Mixer::new(Arc::new(AppSources::default()), &MixerConfig::default());
        let mut cfg = MixerConfig::default();
        let out = m.handle(&args(json!({"cmd": "mixer.setApp", "exe": "Spotify.exe", "azimuth": 200, "group": "Browser", "mute": true})), &mut cfg, &c).unwrap();
        assert_eq!(out.result["placement"]["azimuth"], json!(-160.0));
        assert_eq!(out.result["placement"]["group"], "Browser");
        assert_eq!(
            cfg.placement("spotify").distance,
            2.0,
            "the Browser group's distance"
        );
        m.handle(
            &args(json!({"cmd": "mixer.setApp", "exe": "spotify", "azimuth": null, "group": null})),
            &mut cfg,
            &c,
        )
        .unwrap();
        assert_eq!(
            cfg.placement("spotify").group.as_deref(),
            Some("Music"),
            "back to the rule"
        );
        assert_eq!(cfg.placement("spotify").azimuth, 0.0);
        assert!(m
            .handle(
                &args(json!({"cmd": "mixer.setApp", "exe": "spotify", "group": "Nope"})),
                &mut cfg,
                &c
            )
            .is_err());
        assert!(m
            .handle(
                &args(json!({"cmd": "mixer.setApp", "exe": "spotify", "azimuth": "left"})),
                &mut cfg,
                &c
            )
            .is_err());
        assert!(m
            .handle(
                &args(json!({"cmd": "mixer.setApp", "exe": "C:\\x\\y.exe"})),
                &mut cfg,
                &c
            )
            .is_err());
        m.handle(
            &args(json!({"cmd": "mixer.setApp", "exe": "spotify", "reset": true})),
            &mut cfg,
            &c,
        )
        .unwrap();
        assert!(cfg.app("spotify").is_none());
    }

    #[cfg(not(windows))]
    #[test]
    fn separate_capture_is_refused_with_a_reason_where_unsupported() {
        let main = RenderSettings::default();
        let c = ctx(&main);
        let mut m = Mixer::new(Arc::new(AppSources::default()), &MixerConfig::default());
        let mut cfg = MixerConfig::default();
        let e = m
            .handle(
                &args(json!({"cmd": "mixer.setApp", "exe": "game.exe", "spatialise": true})),
                &mut cfg,
                &c,
            )
            .err()
            .unwrap();
        assert_eq!(e.code, Code::Unsupported);
        assert!(e.message.contains("only on Windows"));
        assert!(cfg.app("game").is_none(), "nothing is saved when refused");
        let e = m
            .handle(
                &args(json!({"cmd": "mixer.setGroup", "name": "Gaming", "spatialise": true})),
                &mut cfg,
                &c,
            )
            .err()
            .unwrap();
        assert_eq!(e.code, Code::Unsupported);
        // Spatialise off is always accepted.
        m.handle(
            &args(json!({"cmd": "mixer.setApp", "exe": "game.exe", "spatialise": false})),
            &mut cfg,
            &c,
        )
        .unwrap();
        assert_eq!(cfg.app("game").and_then(|a| a.spatialise), Some(false));
    }

    #[test]
    fn listing_and_subscribing_report_real_data_only() {
        let main = RenderSettings::default();
        let c = ctx(&main);
        let mut m = Mixer::new(Arc::new(AppSources::default()), &MixerConfig::default());
        let mut cfg = MixerConfig::default();
        let out = m
            .handle(&args(json!({"cmd": "mixer.list"})), &mut cfg, &c)
            .unwrap();
        let v = &out.result;
        assert_eq!(v["available"], json!(cfg!(windows)));
        if !cfg!(windows) {
            assert_eq!(v["apps"], json!([]), "no made-up sessions");
            assert_eq!(v["processLoopback"]["supported"], false);
        }
        assert_eq!(v["processLoopback"]["maxSources"], MAX_SOURCES);
        assert_eq!(v["config"]["groups"].as_array().unwrap().len(), 4);
        let out = m
            .handle(
                &args(json!({"cmd": "mixer.subscribe", "on": true})),
                &mut cfg,
                &c,
            )
            .unwrap();
        assert_eq!(out.result["on"], true);
        assert!(m.sub.active(Instant::now()));
        m.handle(
            &args(json!({"cmd": "mixer.subscribe", "on": false})),
            &mut cfg,
            &c,
        )
        .unwrap();
        assert!(!m.sub.active(Instant::now()));
        assert!(m
            .handle(&args(json!({"cmd": "mixer.subscribe"})), &mut cfg, &c)
            .is_err());
        // Volume and mute need a session that exists.
        let e = m
            .handle(
                &args(json!({"cmd": "mixer.setVolume", "pid": 1234, "volume": 0.5})),
                &mut cfg,
                &c,
            )
            .err()
            .unwrap();
        assert_eq!(e.code, Code::NotFound);
        assert!(m
            .handle(
                &args(json!({"cmd": "mixer.setVolume", "volume": 0.5})),
                &mut cfg,
                &c
            )
            .is_err());
        assert!(m
            .handle(
                &args(json!({"cmd": "mixer.setMute", "pid": -1, "mute": true})),
                &mut cfg,
                &c
            )
            .is_err());
        let e = m
            .handle(
                &args(json!({"cmd": "mixer.setSolo", "pid": 1234, "on": true})),
                &mut cfg,
                &c,
            )
            .err()
            .unwrap();
        assert_eq!(e.code, Code::NotFound);
        // An idle mixer does no work on its tick.
        let out = m.tick(&mut cfg, &c);
        assert!(!out.save && !out.restart);
    }

    /// Sessions kept in memory; volume and mute changes apply to them.
    #[derive(Clone, Default)]
    struct Fake(Arc<std::sync::Mutex<Vec<SessionInfo>>>);

    impl sessions::Backend for Fake {
        fn scan(&mut self, _c: Option<&str>, _h: Option<&str>, _own: u32) -> Vec<SessionInfo> {
            self.0.lock().unwrap().clone()
        }
        fn refresh(&self, sessions: &mut [SessionInfo]) {
            let all = self.0.lock().unwrap();
            for s in sessions.iter_mut() {
                if let Some(x) = all.iter().find(|x| x.key == s.key) {
                    *s = x.clone();
                }
            }
        }
        fn set_volume(&self, key: &str, volume: f32) -> Result<(), String> {
            let mut all = self.0.lock().unwrap();
            let s = all.iter_mut().find(|x| x.key == key).ok_or("ended")?;
            s.volume = Some(volume);
            Ok(())
        }
        fn set_mute(&self, key: &str, mute: bool) -> Result<(), String> {
            let mut all = self.0.lock().unwrap();
            let s = all.iter_mut().find(|x| x.key == key).ok_or("ended")?;
            s.muted = Some(mute);
            Ok(())
        }
    }

    impl Fake {
        fn muted(&self, key: &str) -> Option<bool> {
            self.0
                .lock()
                .unwrap()
                .iter()
                .find(|x| x.key == key)
                .and_then(|s| s.muted)
        }
    }

    fn fake_sessions() -> Vec<SessionInfo> {
        use model::tests::session;
        use model::DeviceRole::*;
        let mut own = session(
            "own",
            std::process::id(),
            "soundstage-engine",
            Headphones,
            SessionState::Active,
        );
        own.own = true;
        let mut already = session("m", 4, "player", Capture, SessionState::Active);
        already.muted = Some(true);
        vec![
            session("g1", 10, "game", Capture, SessionState::Active),
            session("d1", 20, "discord", Capture, SessionState::Active),
            session("d2", 20, "discord", Headphones, SessionState::Inactive),
            session("s1", 30, "spotify", Capture, SessionState::Inactive),
            own,
            already,
        ]
    }

    #[test]
    fn volume_and_mute_act_on_an_app_or_one_session() {
        let main = RenderSettings::default();
        let c = ctx(&main);
        let fake = Fake(Arc::new(std::sync::Mutex::new(fake_sessions())));
        let mut m = Mixer::with_backend(
            Arc::new(AppSources::default()),
            &MixerConfig::default(),
            Box::new(fake.clone()),
        );
        let mut cfg = MixerConfig::default();
        let out = m
            .handle(
                &args(json!({"cmd": "mixer.setVolume", "pid": 20, "volume": 1.7})),
                &mut cfg,
                &c,
            )
            .unwrap();
        assert_eq!(out.result["sessions"], 2, "every session of the app");
        assert!(
            fake.0
                .lock()
                .unwrap()
                .iter()
                .filter(|s| s.pid == 20)
                .all(|s| s.volume == Some(1.0)),
            "clamped to 0..1"
        );
        m.handle(
            &args(json!({"cmd": "mixer.setMute", "sessionKey": "s1", "mute": true})),
            &mut cfg,
            &c,
        )
        .unwrap();
        assert_eq!(fake.muted("s1"), Some(true));
        assert_eq!(fake.muted("g1"), Some(false));
        let list = m
            .handle(&args(json!({"cmd": "mixer.list"})), &mut cfg, &c)
            .unwrap()
            .result;
        let discord = list["apps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["pid"] == 20)
            .unwrap()
            .clone();
        assert_eq!(discord["group"], "Communication");
        assert_eq!(discord["routing"]["code"], "mainIdle");
        assert_eq!(discord["volume"], json!(1.0));
        assert_eq!(discord["sessions"].as_array().unwrap().len(), 2);
        let own = list["apps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["own"] == true)
            .unwrap()
            .clone();
        assert_eq!(own["canSolo"], false);
        assert_eq!(own["routing"]["code"], "self");
    }

    #[test]
    fn active_and_seen_apps_for_automatic_profiles() {
        let main = RenderSettings::default();
        let c = ctx(&main);
        let fake = Fake(Arc::new(std::sync::Mutex::new(fake_sessions())));
        let mut m = Mixer::with_backend(
            Arc::new(AppSources::default()),
            &MixerConfig::default(),
            Box::new(fake.clone()),
        );
        let mut cfg = MixerConfig::default();
        assert!(m.active_apps().is_empty(), "nothing before a scan");
        // Idle: no scans. Watching for automatic profiles: the tick scans.
        m.tick(&mut cfg, &c);
        assert!(m.scanned_at.is_none());
        m.set_auto_watch(true);
        m.tick(&mut cfg, &c);
        assert!(m.scanned_at.is_some());
        assert_eq!(
            m.active_apps(),
            vec!["game", "discord", "player"],
            "Active sessions only, never Soundstage's own"
        );
        let seen = m.seen_apps();
        let names: Vec<&str> = seen.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(
            names,
            vec!["discord.exe", "game.exe", "player.exe", "spotify.exe"]
        );
        assert!(seen[0].2, "discord has one active session of two");
        assert!(!seen[3].2, "spotify is idle");
        fake.0.lock().unwrap().retain(|s| s.exe != "game");
        m.scan_if_stale(&c);
        assert!(
            m.active_apps().contains(&"game".to_string()),
            "a scan under a second old is reused"
        );
        m.scanned_at = Some(Instant::now() - Duration::from_secs(2));
        m.scan_if_stale(&c);
        assert!(!m.active_apps().contains(&"game".to_string()));
    }

    #[test]
    fn solo_mutes_others_and_undoes_exactly_that() {
        let main = RenderSettings::default();
        let c = ctx(&main);
        let fake = Fake(Arc::new(std::sync::Mutex::new(fake_sessions())));
        let mut m = Mixer::with_backend(
            Arc::new(AppSources::default()),
            &MixerConfig::default(),
            Box::new(fake.clone()),
        );
        let mut cfg = MixerConfig::default();
        let out = m
            .handle(
                &args(json!({"cmd": "mixer.setSolo", "pid": 10, "on": true})),
                &mut cfg,
                &c,
            )
            .unwrap();
        assert!(
            out.save,
            "the undo list is saved before anything else happens"
        );
        assert_eq!(out.result["muted"], 3);
        for k in ["d1", "d2", "s1"] {
            assert_eq!(fake.muted(k), Some(true), "{}", k);
        }
        assert_eq!(
            fake.muted("g1"),
            Some(false),
            "the soloed app keeps playing"
        );
        assert_eq!(
            fake.muted("own"),
            Some(false),
            "Soundstage's own output is never muted"
        );
        assert_eq!(cfg.restore.len(), 3);
        // A session that appears during the solo is muted too.
        fake.0.lock().unwrap().push(model::tests::session(
            "n1",
            40,
            "browser",
            model::DeviceRole::Capture,
            SessionState::Active,
        ));
        m.scanned_at = None;
        m.sub.set(Instant::now(), true);
        assert!(m.tick(&mut cfg, &c).save);
        assert_eq!(fake.muted("n1"), Some(true));
        // The user unmuting one themselves takes it off the undo list.
        m.handle(
            &args(json!({"cmd": "mixer.setMute", "sessionKey": "s1", "mute": false})),
            &mut cfg,
            &c,
        )
        .unwrap();
        assert_eq!(cfg.restore.len(), 3);
        // Unsolo restores what the solo muted, and leaves the session that was muted before.
        m.handle(
            &args(json!({"cmd": "mixer.setSolo", "pid": 10, "on": false})),
            &mut cfg,
            &c,
        )
        .unwrap();
        for k in ["d1", "d2", "s1", "n1", "g1"] {
            assert_eq!(fake.muted(k), Some(false), "{}", k);
        }
        assert_eq!(fake.muted("m"), Some(true));
        assert!(cfg.restore.is_empty());
        // Soundstage's own output cannot be soloed.
        assert!(m
            .handle(
                &args(json!({"cmd": "mixer.setSolo", "pid": std::process::id(), "on": true})),
                &mut cfg,
                &c
            )
            .is_err());
    }

    #[test]
    fn a_solo_left_by_a_crash_is_undone_at_the_next_start() {
        let main = RenderSettings::default();
        let c = ctx(&main);
        let mut list = fake_sessions();
        list.iter_mut().find(|s| s.key == "d1").unwrap().muted = Some(true);
        // Spotify came back as a new session, still muted (Windows remembered it).
        list.retain(|s| s.key != "s1");
        let mut again = model::tests::session(
            "s9",
            31,
            "spotify",
            model::DeviceRole::Capture,
            SessionState::Active,
        );
        again.muted = Some(true);
        list.push(again);
        let fake = Fake(Arc::new(std::sync::Mutex::new(list)));
        let mut cfg = MixerConfig {
            restore: vec![
                RestoreEntry {
                    session: "d1".into(),
                    pid: 20,
                    exe: "discord".into(),
                    was_muted: false,
                },
                RestoreEntry {
                    session: "s1".into(),
                    pid: 30,
                    exe: "spotify".into(),
                    was_muted: false,
                },
                RestoreEntry {
                    session: "gone".into(),
                    pid: 50,
                    exe: "closed".into(),
                    was_muted: false,
                },
            ],
            ..Default::default()
        };
        let mut m = Mixer::with_backend(
            Arc::new(AppSources::default()),
            &cfg,
            Box::new(fake.clone()),
        );
        assert!(m.tick(&mut cfg, &c).save);
        assert_eq!(fake.muted("d1"), Some(false));
        assert_eq!(fake.muted("s9"), Some(false), "found again by executable");
        assert_eq!(
            fake.muted("m"),
            Some(true),
            "a mute the user made is left alone"
        );
        assert_eq!(
            cfg.restore.len(),
            1,
            "an app that is not back yet stays on the list"
        );
        // A session that was already there and that the user mutes later is not touched.
        cfg.restore[0].exe = "player".into();
        m.scanned_at = None;
        m.sub.set(Instant::now(), true);
        m.tick(&mut cfg, &c);
        assert_eq!(fake.muted("m"), Some(true));
    }

    #[test]
    fn a_session_asks_for_one_restart_only_when_an_app_needs_separating() {
        // Without supported process loopback nothing is ever wanted.
        let main = RenderSettings::default();
        let sources = Arc::new(AppSources::default());
        let mut cfg = MixerConfig::default();
        cfg.app_mut("game").unwrap().spatialise = Some(true);
        let mut m = Mixer::new(sources.clone(), &cfg);
        assert_eq!(sources.wanted(), process_loopback_supported());
        let mut c = ctx(&main);
        c.live = true;
        // No app with that name has a session here, so no restart either way.
        assert!(!m.reconcile(&cfg, &c));
    }
    #[test]
    fn the_event_says_per_app_whether_it_is_still_in_the_main_mix_and_lists_outputs() {
        use crate::wasapi::DeviceInfo;
        use model::tests::session;
        use model::DeviceRole::*;
        let main = RenderSettings::default();
        let devices = vec![
            DeviceInfo {
                id: "capture".into(),
                name: "Speakers (Virtual Audio Driver)".into(),
                ..Default::default()
            },
            DeviceInfo {
                id: "headphones".into(),
                name: "Headphones (WH-1000XM5 Stereo)".into(),
                ..Default::default()
            },
            DeviceInfo {
                id: "steam".into(),
                name: "Speakers (Steam Streaming Speakers)".into(),
                ..Default::default()
            },
        ];
        let mut c = ctx(&main);
        c.capture = Some(("capture", "Speakers (Virtual Audio Driver)"));
        c.headphones = Some(("headphones", "Headphones (WH-1000XM5 Stereo)"));
        c.outputs = &devices;
        let fake = Fake(Arc::new(std::sync::Mutex::new(fake_sessions())));
        let mut m = Mixer::with_backend(
            Arc::new(AppSources::default()),
            &MixerConfig::default(),
            Box::new(fake.clone()),
        );
        let mut cfg = MixerConfig::default();
        let app_of = |v: &Value, pid: u32| {
            v["apps"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["pid"] == pid)
                .unwrap()
                .clone()
        };
        let list = m
            .handle(&args(json!({"cmd": "mixer.list"})), &mut cfg, &c)
            .unwrap()
            .result;
        assert_eq!(
            app_of(&list, 10)["mainMix"],
            json!({"state": "heard", "via": "capture", "device": null})
        );
        assert_eq!(
            app_of(&list, 30)["mainMix"]["state"],
            "unknown",
            "an idle app cannot be told yet"
        );
        assert_eq!(
            list["apps"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["own"] == true)
                .unwrap()["mainMix"],
            Value::Null
        );
        let outs = list["outputs"].as_array().unwrap();
        assert_eq!(outs.len(), 3);
        assert_eq!(outs[0]["role"], "capture");
        assert_eq!(
            outs[0]["playing"].as_array().unwrap().len(),
            3,
            "game, discord and the muted player play to the capture device"
        );
        assert_eq!(outs[2]["role"], "other");
        assert_eq!(outs[2]["virtual"], true);
        // The user sends the game to Steam Streaming Speakers in Windows' volume mixer: its old
        // session goes idle and a new one plays there. The next event says so.
        {
            let mut all = fake.0.lock().unwrap();
            all.iter_mut().find(|s| s.key == "g1").unwrap().state = SessionState::Inactive;
            let mut moved = session("g2", 10, "game", Other, SessionState::Active);
            moved.device_id = "steam".into();
            moved.device_name = "Speakers (Steam Streaming Speakers)".into();
            all.push(moved);
        }
        let list = m
            .handle(&args(json!({"cmd": "mixer.list"})), &mut cfg, &c)
            .unwrap()
            .result;
        assert_eq!(
            app_of(&list, 10)["mainMix"],
            json!({"state": "clear", "via": null, "device": "Speakers (Steam Streaming Speakers)"})
        );
        assert_eq!(
            list["outputs"][2]["playing"],
            json!([{"pid": 10, "name": "game"}])
        );
    }
}

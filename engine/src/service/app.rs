//! The app's logic: device choice, spatial audio on and off, the test sound, sound and
//! tracking settings, and switching the Windows output. Every change happens on one
//! command thread, in order, so two clicks (or a click and a shortcut) never race.

use super::device_choice::{self, Choice};
use super::headphones::HeadphonesService;
use super::output_route;
use super::profiles;
use super::protocol::{self, emit, log, Args, CmdError, Code, Responder};
use super::settings::AppSettings;
use super::update;
use crate::devices::{DeviceEvent, DeviceState, DeviceWatcher};
use crate::diag::{unix_ms, EngineState, ErrorRecord, Monitor};
use crate::dsp::SpeakerLayout;
use crate::engine::{EngineEvent, EngineHost, EngineOptions};
use crate::fault::{default_message, Fault, FaultReason, Side};
use crate::recovery::{Decision, Recovery};
use crate::ring::LatencyMode;
use crate::wasapi::{self, layout_name, DeviceInfo, DeviceKind};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

mod auto_cmds;
mod calib_cmds;
mod correction_cmds;
mod defaults_cmds;
mod devices_cmds;
mod finder_cmds;
mod mixer_cmds;
mod output_cmds;
mod spatial_cmds;

/// The spatial.* and hrtf.* commands (see app/spatial_cmds.rs).
const SPATIAL_COMMANDS: &[&str] = &[
    "spatial.getLayout",
    "spatial.setLayout",
    "spatial.testSpeaker",
    "hrtf.list",
    "hrtf.validate",
    "hrtf.import",
    "hrtf.export",
    "hrtf.remove",
    "hrtf.preview",
];

/// The fx.* and room.* commands (see dsp/fx/control.rs).
const FX_COMMANDS: &[&str] = &[
    "fx.get",
    "fx.set",
    "fx.reset",
    "fx.presets",
    "fx.savePreset",
    "fx.deletePreset",
    "fx.import",
    "fx.export",
    "fx.spectrum",
    "fx.audition",
    "room.get",
    "room.set",
    "room.compare",
    "room.importIr",
    "room.clearIr",
];

pub type Job = Box<dyn FnOnce(&mut AppService) + Send>;

#[derive(Clone)]
pub struct Poster(Sender<Job>);

impl Poster {
    pub fn post(&self, job: impl FnOnce(&mut AppService) + Send + 'static) {
        let _ = self.0.send(Box::new(job));
    }
}

pub struct AppService {
    engine: Arc<EngineHost>,
    settings: AppSettings,
    poster: Poster,
    max_channels: HashMap<String, usize>,
    since_start: Instant,
    devices: Vec<DeviceInfo>,
    output: Option<DeviceInfo>,
    source: Option<DeviceInfo>,
    /// The output the user picked in this run: headphones that connect do not replace it.
    picked_output: Option<String>,
    is_on: bool,
    testing: bool,
    /// The EQ "Find your EQ" is playing, if it is open.
    audition: Option<finder_cmds::Audition>,
    direct_compare: bool,
    /// The capture device Soundstage made the Windows output, until that is undone.
    routed_output: Option<String>,
    /// Whether the Windows output moved away from the capture device (app/output_cmds.rs).
    output_watch: output_route::Watch,
    /// A default-device notification arrived since the watch last looked.
    output_check: bool,
    /// When the service started; the clock for the output watch.
    born: Instant,
    is_fixing: bool,
    refreshing: bool,
    /// A device changed while the list was being read: read it again.
    refresh_again: bool,
    tracker_missing: bool,
    /// Windows could not start the motion sensor: Fix tracker is needed.
    tracker_blocked: bool,
    error: Option<String>,
    status_text: String,
    status_kind: &'static str,
    faults_this_session: u32,
    /// When to restart live audio after it stopped by itself, and its history.
    recovery: Recovery,
    /// Diagnostics: rolled-up audio counters, error and device-event history.
    monitor: Monitor,
    /// Windows device notifications (None if they could not be registered).
    watcher: Option<DeviceWatcher>,
    /// When each device last reported a format change.
    format_changes: HashMap<String, Instant>,
    update: Option<(String, String)>,
    pub headphones: HeadphonesService,
    tracking: Arc<AtomicBool>,
    timers_stop: Arc<AtomicBool>,
    done: bool,
    /// Control side of the processing chain and room stage (dsp/fx, dsp/room).
    fx: crate::dsp::fx::FxHandle,
    /// The speaker the test sound is playing from (a channel-mask bit), if any.
    speaker_test: Option<u32>,
    /// The speaker the next test session should use.
    speaker_test_next: Option<u32>,
    /// The calibration listening test (see app/calib_cmds.rs).
    calib: calib_cmds::CalibState,
    /// Per-app mixer and routing (see mixer/ and app/mixer_cmds.rs).
    mixer: crate::mixer::Mixer,
    /// The reply for the `mixer.*` command just run.
    mixer_reply: Option<Result<Value, CmdError>>,
    /// Automatic profile switching (see auto_profiles.rs and app/auto_cmds.rs).
    auto: super::auto_profiles::Switcher,
    /// Headphone correction: the model in use and its headphones' sound (app/correction_cmds.rs).
    hpc: correction_cmds::HpcState,
    game_view: Arc<crate::gameview::GameView>,
    game_view_thread: Option<std::thread::JoinHandle<()>>,
}

impl AppService {
    pub fn new() -> (AppService, Receiver<Job>) {
        let (tx, rx) = channel::<Job>();
        let poster = Poster(tx);
        let p2 = poster.clone();
        let events: Arc<dyn Fn(EngineEvent) + Send + Sync> = Arc::new(move |e| match e {
            EngineEvent::StateChanged => p2.post(|a| a.on_engine_state_changed()),
            // Remember which session faulted: by the time the command thread handles it, a
            // new session may already be running.
            EngineEvent::Faulted { session, fault } => {
                p2.post(move |a| a.on_engine_faulted(session, fault))
            }
            EngineEvent::Log(m) => log(&m),
        });
        let engine = Arc::new(EngineHost::new(events));
        let mut settings = AppSettings::load();
        settings.mixer.sanitize();
        settings.auto_profiles.sanitize();
        settings.use_defaults.sanitize();
        let mixer = crate::mixer::Mixer::new(engine.app_sources.clone(), &settings.mixer);
        let fx = crate::dsp::fx::FxHandle::new(&settings.processing, &settings.room);
        let app = AppService {
            engine,
            settings,
            poster,
            max_channels: HashMap::new(),
            since_start: Instant::now(),
            devices: Vec::new(),
            output: None,
            source: None,
            picked_output: None,
            is_on: false,
            testing: false,
            direct_compare: false,
            routed_output: None,
            output_watch: Default::default(),
            output_check: false,
            born: Instant::now(),
            is_fixing: false,
            refreshing: false,
            refresh_again: false,
            tracker_missing: false,
            tracker_blocked: false,
            // A settings file that could not be read is shown, not silently replaced.
            error: super::settings::take_load_issue(),
            status_text: "Off".into(),
            status_kind: "idle",
            faults_this_session: 0,
            recovery: Recovery::default(),
            monitor: Monitor::default(),
            watcher: None,
            format_changes: HashMap::new(),
            update: None,
            headphones: HeadphonesService::new(),
            tracking: Arc::new(AtomicBool::new(true)),
            timers_stop: Arc::new(AtomicBool::new(false)),
            done: false,
            fx,
            speaker_test: None,
            speaker_test_next: None,
            calib: Default::default(),
            mixer,
            mixer_reply: None,
            auto: Default::default(),
            hpc: Default::default(),
            game_view: Default::default(),
            game_view_thread: None,
            audition: None,
        };
        app.engine.set_fx(app.fx.clone());
        // Processing overlay, room and match direct, from the settings in effect.
        app.apply_sound();
        app.engine.render.spatial.publish_layout(
            app.settings
                .spatial
                .clone()
                .validated()
                .unwrap_or_default()
                .resolve(),
        );
        app.apply_pose_settings();
        app.game_view.configure(&app.settings.game_view);
        (app, rx)
    }

    pub fn poster(&self) -> Poster {
        self.poster.clone()
    }

    /// Runs the command loop on the calling thread until shutdown.
    pub fn run(mut self, rx: Receiver<Job>) {
        wasapi::com_init();
        self.startup();
        while !self.done {
            let Ok(job) = rx.recv() else { break };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&mut self)));
            if let Err(e) = result {
                let msg = e
                    .downcast_ref::<&str>()
                    .map(|s| s.to_string())
                    .or_else(|| e.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "unknown error".into());
                log(&format!("command failed: {}", msg));
                protocol::record_error("internal", &msg);
                protocol::mark_failed(msg.clone());
                emit(
                    "error",
                    json!({ "message": format!("Something went wrong: {}", msg) }),
                );
            }
        }
    }

    fn every(&self, period: Duration, mut tick: impl FnMut() + Send + 'static) {
        let stop = self.timers_stop.clone();
        let _ = std::thread::Builder::new()
            .name("timer".into())
            .spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(period);
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    tick();
                }
            });
    }

    fn startup(&mut self) {
        self.refresh_devices_now(false);
        {
            let (engine, tracking) = (self.engine.clone(), self.tracking.clone());
            self.every(Duration::from_millis(33), move || {
                emit_status(&engine, &tracking)
            });
        }
        {
            // Tracking diagnostics, ten times a second while head tracking runs.
            let (engine, tracking) = (self.engine.clone(), self.tracking.clone());
            self.every(Duration::from_millis(100), move || {
                if engine.is_running() && tracking.load(Ordering::Relaxed) {
                    emit("tracking", engine.pose.diagnostics().to_json());
                }
            });
        }
        {
            // Head movement as the camera in games.
            let (engine, tracking) = (self.engine.clone(), self.tracking.clone());
            let (view, stop) = (self.game_view.clone(), self.timers_stop.clone());
            self.game_view_thread = std::thread::Builder::new()
                .name("game view".into())
                .spawn(move || {
                    view.run(
                        &engine.pose,
                        || engine.is_running() && tracking.load(Ordering::Relaxed),
                        || stop.load(Ordering::Relaxed),
                    )
                })
                .ok();
        }
        let p = self.poster.clone();
        self.every(Duration::from_millis(200), move || {
            p.post(|a| a.update_running_status())
        });
        // Restarts after a fault are timed here (and triggered at once by device
        // notifications); diagnostics roll up once a second.
        let p = self.poster.clone();
        self.every(Duration::from_millis(250), move || {
            p.post(|a| a.recovery_tick())
        });
        let p = self.poster.clone();
        self.every(Duration::from_millis(1000), move || {
            p.post(|a| a.diagnostics_tick())
        });
        let p = self.poster.clone();
        self.every(Duration::from_millis(200), move || {
            p.post(|a| a.mixer_tick())
        });
        let p = self.poster.clone();
        self.every(Duration::from_millis(500), move || {
            p.post(|a| a.output_watch_tick())
        });
        let p = self.poster.clone();
        match DeviceWatcher::start(Arc::new(move |e| p.post(move |a| a.on_device_event(e)))) {
            Ok(w) => self.watcher = Some(w),
            Err(e) => log(&format!("device notifications unavailable: {}", e)),
        }
        let render = self.engine.render.clone();
        self.every(Duration::from_millis(500), move || render.spatial.collect()); // frees what the renderer handed back
        if self.settings.spatial_on && self.output.is_some() && self.source.is_some() {
            self.set_spatial(true);
        } else if self.settings.spatial_on {
            // Left on last time, but a device is missing: wait for it.
            let reason = if self.output.is_none() {
                FaultReason::OutputMissing
            } else {
                FaultReason::SourceMissing
            };
            self.recovery.on_fault(Instant::now(), reason);
        }
        self.emit_state();
        self.devices_startup();
        self.headphones.start();
        self.correction_startup();
        if self.settings.check_for_updates {
            let p = self.poster.clone();
            std::thread::spawn(move || {
                if let Some(found) = update::find_newer() {
                    p.post(move |a| {
                        a.update = Some(found);
                        a.emit_state();
                    });
                }
            });
        }
    }

    // ---------------------------------------------------------------- commands

    /// Called on the stdin thread: reads the arguments and queues the work.
    pub fn handle(poster: &Poster, headphones: &HeadphonesService, a: Args) {
        let cmd = a.cmd();
        if cmd.starts_with("hp.") {
            headphones.handle(&a);
            return;
        }
        if cmd.starts_with("fx.") || cmd.starts_with("room.") {
            if !FX_COMMANDS.contains(&cmd.as_str()) {
                protocol::mark_unknown_command();
                log(&format!("unknown command: {}", cmd));
                return;
            }
            poster.post(move |s| s.handle_fx(&a));
            return;
        }
        if cmd.starts_with("mixer.") {
            if !crate::mixer::COMMANDS.contains(&cmd.as_str()) {
                protocol::mark_unknown_command();
                log(&format!("unknown command: {}", cmd));
                return;
            }
            poster.post(move |s| s.handle_mixer(&a));
            return;
        }
        if cmd.starts_with("tracking.") {
            if !matches!(
                cmd.as_str(),
                "tracking.recenter" | "tracking.snapshot" | "tracking.setConfig"
            ) {
                protocol::mark_unknown_command();
                log(&format!("unknown command: {}", cmd));
                return;
            }
            poster.post(move |s| s.tracking_command(&a));
            return;
        }
        match cmd.as_str() {
            "gameView.setConfig" => poster.post(move |s| {
                match s.settings.game_view.apply_command(&a.0) {
                    Ok(()) => {
                        s.settings.save();
                        s.game_view.configure(&s.settings.game_view);
                    }
                    Err(e) => {
                        log(&e);
                        protocol::mark_rejected(e);
                    }
                }
                s.emit_state();
            }),
            "hello" => poster.post(|s| {
                s.emit_state();
                s.headphones.emit_state();
                s.correction_refresh(true);
            }),
            "refreshDevices" => {
                let force = a.bool_or("force", false);
                poster.post(move |s| s.refresh_devices(force));
            }
            "selectOutput" => {
                let id = a.str("id");
                poster.post(move |s| s.select_output(id));
            }
            "selectSource" => {
                let id = a.str("id");
                poster.post(move |s| s.select_source(id));
            }
            "setSpatial" => {
                let on = a.bool_or("on", false);
                poster.post(move |s| s.set_spatial(on));
            }
            "toggleSpatial" => poster.post(|s| {
                let on = !s.is_on;
                s.set_spatial(on);
            }),
            "testSound" => poster.post(|s| s.toggle_test_sound()),
            "recenter" => poster.post(|s| {
                if s.engine.is_running() {
                    s.engine.pose.recenter();
                }
            }),
            "directCompare" => {
                let on = a.bool_or("on", false);
                poster.post(move |s| {
                    s.direct_compare = on;
                    s.engine.bypass.store(on, Ordering::Relaxed);
                    s.emit_state();
                });
            }
            "fixTracker" => poster.post(|s| s.fix_tracker()),
            "dismissError" => poster.post(|s| {
                s.error = None;
                if !s.engine.is_running() {
                    s.update_idle_status();
                }
                s.emit_state();
            }),
            "setSetting" => {
                let key = a.str("key").unwrap_or_default();
                let flag = a.bool_or("value", true);
                let number = a.num("value");
                if key == "earProfile" {
                    let id = a.str("value").unwrap_or_default();
                    poster.post(move |s| s.set_ear_profile(&id));
                } else {
                    poster.post(move |s| s.set_setting(&key, flag, number));
                }
            }
            "audio.diagnostics" => poster.post(|s| s.emit_diagnostics()),
            "audio.retry" => poster.post(|s| s.retry_now()),
            "audio.setBuffering" => {
                let queue = a.num("queueMs");
                let max_queue = a.num("maxQueueMs");
                let output = a.num("outputMs");
                let adaptive = a.0.get("adaptive").and_then(Value::as_bool);
                poster.post(move |s| s.set_buffering(queue, max_queue, output, adaptive));
            }
            "shutdown" => poster.post(|s| s.shutdown()),
            c if c.starts_with("devices.")
                || c.starts_with("calib.")
                || c.starts_with("correction.")
                || c.starts_with("defaults.")
                || c.starts_with("output.") =>
            {
                if !Self::is_feature_command(c) {
                    log(&format!("unknown command: {}", c));
                    protocol::mark_unknown_command();
                    return;
                }
                poster.post(move |s| {
                    if let Err(e) = s.feature_command(&a) {
                        log(&format!("{}: {}", a.cmd(), e.message));
                    }
                });
            }
            c if c.starts_with("spatial.") || c.starts_with("hrtf.") => {
                if !SPATIAL_COMMANDS.contains(&c) {
                    log(&format!("unknown command: {}", c));
                    protocol::mark_unknown_command();
                    return;
                }
                let c = c.to_string();
                poster.post(move |s| s.handle_spatial(&c, &a));
            }
            other => {
                log(&format!("unknown command: {}", other));
                protocol::mark_unknown_command();
            }
        }
    }

    /// Protocol 2 entry point, called on the stdin thread for every app command (not
    /// headphone commands) once it has been parsed and checked. Commands this function
    /// does not answer itself go through `handle` as before; a job queued right after
    /// theirs then answers the request id, so the reply reflects the finished command.
    pub fn handle_request(
        poster: &Poster,
        headphones: &HeadphonesService,
        a: Args,
        r: Responder,
        guard: super::PendingGuard,
    ) {
        let cmd = a.cmd();
        match cmd.as_str() {
            "hello" => {
                let client = a.str("client");
                let client_protocol = a.num("protocol").map(|v| v.max(0.0) as u32).unwrap_or(1);
                poster.post(move |s| {
                    let _pending = guard;
                    s.emit_state();
                    s.headphones.emit_state();
                    s.emit_calibration();
                    s.correction_refresh(true);
                    let info = engine_info(client, client_protocol);
                    emit("engineInfo", info.clone());
                    r.ok(info);
                });
            }
            c if c.starts_with("profile.") => poster.post(move |s| {
                let _pending = guard;
                let result = s.profile_command(&a);
                r.finish(result);
            }),
            // Device management, calibration, headphone correction, the defaults switch and
            // the Windows output notice answer with their own results.
            c if c.starts_with("devices.")
                || c.starts_with("calib.")
                || c.starts_with("correction.")
                || c.starts_with("defaults.")
                || c.starts_with("output.") =>
            {
                if !Self::is_feature_command(c) {
                    log(&format!("unknown command: {}", c));
                    if r.has_id() {
                        r.err(CmdError::new(
                            Code::UnknownCommand,
                            format!("unknown command: {}", c),
                        ));
                    }
                    return;
                }
                poster.post(move |s| {
                    let _pending = guard;
                    let result = s.feature_command(&a);
                    r.finish(result);
                });
            }
            "shutdown" => poster.post(move |s| {
                drop(guard);
                r.ok(json!({}));
                s.shutdown();
            }),
            _ => {
                Self::handle(poster, headphones, a.clone());
                if protocol::take_unknown_command() {
                    if r.has_id() {
                        r.err(CmdError::new(
                            Code::UnknownCommand,
                            format!("unknown command: {}", cmd),
                        ));
                    }
                    return;
                }
                poster.post(move |s| {
                    let _pending = guard;
                    let result = s.finish_request(&a);
                    r.finish(result);
                });
            }
        }
    }

    /// The reply to a command `handle` has just carried out, read from the state it left.
    fn finish_request(&mut self, a: &Args) -> Result<Value, CmdError> {
        if let Some(reason) = protocol::take_failed() {
            return Err(CmdError::new(
                Code::Internal,
                format!("The command failed: {}", reason),
            ));
        }
        if let Some(reason) = protocol::take_rejected() {
            return Err(CmdError::invalid(reason));
        }
        match a.cmd().as_str() {
            "selectOutput" => {
                let want = a.str("id");
                if self.output.as_ref().map(|d| d.id.clone()) != want {
                    return Err(CmdError::new(
                        Code::DeviceNotFound,
                        "That audio device is not available.",
                    ));
                }
                Ok(json!({ "outputId": want }))
            }
            "selectSource" => {
                let want = a.str("id");
                if self.source.as_ref().map(|d| d.id.clone()) != want {
                    return Err(CmdError::new(
                        Code::DeviceNotFound,
                        "That audio device is not available.",
                    ));
                }
                Ok(json!({ "sourceId": want }))
            }
            "setSetting" => Ok(json!({ "key": a.str("key") })),
            "setSpatial" | "toggleSpatial" | "testSound" => {
                Ok(json!({ "isOn": self.is_on, "testing": self.testing, "error": self.error }))
            }
            "directCompare" => Ok(json!({ "on": self.direct_compare })),
            "audio.diagnostics" => Ok(self.diagnostics_snapshot()),
            "tracking.snapshot" => Ok(self.engine.pose.diagnostics().to_json()),
            // The layout event's data, a superset of `spatial_state()` (the app's window may not get the event).
            "spatial.getLayout" | "spatial.setLayout" | "spatial.testSpeaker" => {
                Ok(self.layout_json())
            }
            "hrtf.list" | "hrtf.import" | "hrtf.remove" | "hrtf.validate" | "hrtf.export" => {
                Ok(self.hrtf_reply(a.cmd().as_str()))
            }
            "hrtf.preview" => {
                Ok(json!({ "playing": self.testing, "id": self.settings.ear_profile }))
            }
            c if c.starts_with("fx.") || c.starts_with("room.") => {
                Ok(crate::dsp::fx::control::state_json(
                    &self.fx,
                    &self.settings.processing,
                    &self.settings.room,
                    None,
                    None,
                ))
            }
            "tracking.setConfig" => {
                Ok(json!({ "trackingConfig": self.settings.tracking_config.sanitized().to_json() }))
            }
            "gameView.setConfig" => Ok(json!({ "gameView": self.game_view_json() })),
            c if c.starts_with("mixer.") => {
                self.mixer_reply.take().unwrap_or_else(|| Ok(json!({})))
            }
            _ => Ok(json!({})),
        }
    }

    fn is_feature_command(c: &str) -> bool {
        devices_cmds::DEVICES_COMMANDS.contains(&c)
            || calib_cmds::CALIB_COMMANDS.contains(&c)
            || correction_cmds::CORRECTION_COMMANDS.contains(&c)
            || defaults_cmds::DEFAULTS_COMMANDS.contains(&c)
            || output_cmds::OUTPUT_COMMANDS.contains(&c)
    }

    /// A `devices.`, `calib.`, `correction.`, `defaults.` or `output.` command (see
    /// app/devices_cmds.rs, app/calib_cmds.rs, app/correction_cmds.rs, app/defaults_cmds.rs
    /// and app/output_cmds.rs).
    fn feature_command(&mut self, a: &Args) -> Result<Value, CmdError> {
        let cmd = a.cmd();
        if cmd.starts_with("devices.") {
            self.devices_command(a)
        } else if cmd.starts_with("correction.") {
            self.correction_command(a)
        } else if cmd.starts_with("defaults.") {
            self.defaults_command(a)
        } else if cmd.starts_with("output.") {
            self.output_command(a)
        } else {
            self.calib_command(a)
        }
    }

    // ---------------------------------------------------------------- profiles

    fn profile_command(&mut self, a: &Args) -> Result<Value, CmdError> {
        let store = profiles::Store::open_default()?;
        let name = a.str("name").unwrap_or_default();
        let new_name = a.str("newName").unwrap_or_default();
        let result = match a.cmd().as_str() {
            "profile.list" => return self.profile_list(&store),
            "profile.autoGet" | "profile.autoSet" => return self.auto_command(a, &store),
            "profile.create" => {
                let base = if a.str("from").as_deref() == Some("default") {
                    AppSettings::default()
                } else {
                    self.settings.clone()
                };
                json!({ "name": store.create(&name, &profiles::snapshot(&base))? })
            }
            "profile.saveCurrent" => {
                let (stored, created) = store.save(&name, &profiles::snapshot(&self.settings))?;
                json!({ "name": stored, "created": created })
            }
            "profile.apply" => {
                let (stored, map) = store.read(&name)?;
                let mut result = self.apply_profile(&map)?;
                // A choice made by hand: automatic switching must not undo it.
                self.auto.manual();
                self.settings.active_profile = Some(stored.clone());
                self.settings.save();
                self.emit_state();
                result["name"] = json!(stored);
                result
            }
            "profile.delete" => {
                let stored = store.delete(&name)?;
                if self
                    .settings
                    .active_profile
                    .as_deref()
                    .map(|n| n.eq_ignore_ascii_case(&stored))
                    .unwrap_or(false)
                {
                    self.settings.active_profile = None;
                    self.settings.save();
                }
                json!({ "name": stored })
            }
            "profile.duplicate" => json!({ "name": store.duplicate(&name, &new_name)? }),
            "profile.rename" => {
                let (old, new) = store.rename(&name, &new_name)?;
                let renamed_rules = self.settings.auto_profiles.rename_profile(&old, &new);
                if self.settings.active_profile.as_deref() == Some(old.as_str()) {
                    self.settings.active_profile = Some(new.clone());
                }
                if renamed_rules || self.settings.active_profile.as_deref() == Some(new.as_str()) {
                    self.settings.save();
                }
                json!({ "name": new, "from": old })
            }
            "profile.import" => {
                let path = a.str("path").unwrap_or_default();
                json!({ "name": store.import(&path, a.str("name").as_deref(), a.bool_or("overwrite", false))? })
            }
            "profile.export" => {
                let path = a.str("path").unwrap_or_default();
                let (stored, written) =
                    store.export(&name, &path, a.bool_or("overwrite", false))?;
                json!({ "name": stored, "path": written.to_string_lossy() })
            }
            other => {
                return Err(CmdError::new(
                    Code::UnknownCommand,
                    format!("unknown command: {}", other),
                ))
            }
        };
        if let Ok(list) = self.profile_list(&store) {
            emit("profiles", list);
        }
        Ok(result)
    }

    fn profile_list(&self, store: &profiles::Store) -> Result<Value, CmdError> {
        let active = self.settings.active_profile.clone();
        let names = store.list()?;
        let list: Vec<Value> = names
            .iter()
            .map(|n| json!({ "name": n, "active": active.as_deref() == Some(n.as_str()) }))
            .collect();
        Ok(json!({ "profiles": list, "active": active }))
    }

    /// Puts a profile's settings into effect through the same paths as the individual
    /// setting commands, restarting a running session only if something that needs a
    /// restart changed. A device the profile names that is not connected now, or an ear
    /// profile this build lacks, keeps the current choice and is listed in "notes".
    fn apply_profile(&mut self, map: &serde_json::Map<String, Value>) -> Result<Value, CmdError> {
        let mut next = profiles::merged(&self.settings, map)?;
        // A solo's pending undo list is the moment's state, not part of a profile.
        next.mixer.restore = self.settings.mixer.restore.clone();
        next.mixer.sanitize();
        let mut notes: Vec<String> = Vec::new();
        let present = |id: &str| self.devices.iter().any(|d| d.id == id);
        notes.extend(keep_if_missing(
            &mut next.output_id,
            &self.settings.output_id,
            present,
            "The profile's headphones are not connected, so the current ones were kept.",
        ));
        let output_id = next.output_id.clone();
        notes.extend(keep_if_missing(
            &mut next.source_id,
            &self.settings.source_id,
            |id| present(id) && output_id.as_deref() != Some(id),
            "The profile's capture device is not available, so the current one was kept.",
        ));
        if !crate::dsp::hrtf_set::profiles()
            .iter()
            .any(|p| p.id == next.ear_profile)
        {
            notes.push(format!(
                "The ear profile \"{}\" is not available, so the current one was kept.",
                next.ear_profile
            ));
            next.ear_profile = self.settings.ear_profile.clone();
        }
        // The same ranges the individual setting commands allow.
        next.room_percent = next.room_percent.round().clamp(0.0, 100.0);
        next.prediction_ms = next.prediction_ms.round().clamp(0.0, 250.0);
        next.latency = next.latency.clamp(0, 2);
        next.engine = next.engine.clamp(0, 1);

        let changed = profiles::changed_keys(&self.settings, &next);
        // While the defaults play, the profile's ear model is stored for later and changes
        // nothing that plays now.
        let ear_model_plays = !self.defaults_on();
        let needs_restart = changed.iter().any(|k| {
            !profiles::LIVE_KEYS.contains(&k.as_str())
                && (ear_model_plays || !matches!(k.as_str(), "EarProfile" | "MeasuredModel"))
        });
        let route = next.auto_switch_output && !self.settings.auto_switch_output;
        let output_changed = next.output_id != self.settings.output_id;
        let source_changed = next.source_id != self.settings.source_id;
        self.settings = next;
        if output_changed {
            self.picked_output = self.settings.output_id.clone();
            self.output = self
                .devices
                .iter()
                .find(|d| Some(&d.id) == self.settings.output_id.as_ref())
                .cloned();
        }
        if source_changed {
            self.source = self
                .devices
                .iter()
                .find(|d| Some(&d.id) == self.settings.source_id.as_ref())
                .cloned();
        }
        self.apply_pose_settings();
        // Processing chain, room stage and speaker layout apply live.
        self.settings.processing.sanitize();
        self.settings.room.sanitize();
        if let Err(e) = self.fx.sync_ir(self.settings.room.ir_path.as_deref()) {
            log(&format!("profile: {}", e));
            notes.push(format!(
                "The profile's impulse response could not be loaded: {}",
                e
            ));
        }
        self.fx
            .update(&self.settings.processing, &self.settings.room);
        self.apply_sound();
        self.publish_spatial();
        if route && self.is_on {
            self.route_output_to_source();
        }
        let restarted = needs_restart && (self.is_on || self.testing);
        if needs_restart {
            self.restart_if_running();
        }
        if !self.engine.is_running() {
            self.update_idle_status();
        }
        Ok(json!({ "changed": changed, "restarted": restarted, "notes": notes }))
    }

    /// Switches to another ear profile; a running engine restarts with it.
    fn set_ear_profile(&mut self, id: &str) {
        let list = crate::dsp::hrtf_set::profiles();
        if !list.iter().any(|p| p.id == id) {
            protocol::mark_rejected(format!("unknown ear profile: {}", id));
            log(&format!("unknown ear profile: {}", id));
            self.emit_state();
            return;
        }
        if self.settings.ear_profile != id {
            let before = self.sound();
            let old = std::mem::replace(&mut self.settings.ear_profile, id.to_string());
            self.settings.use_defaults.note_ear_choice(&old, id);
            self.settings.save();
            // While the defaults play, the choice is stored and nothing that plays changes.
            let after = self.sound();
            self.apply_ear_model(&before, &after);
        }
        self.emit_state();
    }

    fn set_setting(&mut self, key: &str, flag: bool, number: Option<f64>) {
        match key {
            "measuredModel" => {
                let before = self.sound();
                self.settings.measured_model = flag;
                let after = self.sound();
                self.apply_ear_model(&before, &after);
            }
            "matchDirect" => {
                self.settings.match_direct = flag;
                self.engine
                    .render
                    .set_match_direct(self.sound().match_direct); // applies immediately
            }
            "roomPercent" => {
                self.settings.room_percent = number.unwrap_or(15.0).round().clamp(0.0, 100.0);
                self.apply_builtin_room();
            }
            "tracking" => {
                self.settings.tracking = flag;
                self.apply_pose_settings();
            }
            "autoCenter" => {
                self.settings.auto_center = flag;
                self.apply_pose_settings();
            }
            "predictionMs" => {
                self.settings.prediction_ms = number.unwrap_or(100.0).round().clamp(0.0, 250.0);
                self.apply_pose_settings();
            }
            "autoSwitchOutput" => {
                self.settings.auto_switch_output = flag;
                if flag && self.is_on {
                    self.route_output_to_source();
                }
            }
            "latency" => {
                self.settings.latency = number.unwrap_or(0.0).round().clamp(0.0, 2.0) as i32;
                self.restart_if_running();
            }
            "engine" => {
                // The app sees the new value in the next state and restarts with the other
                // engine; only the value is stored here.
                self.settings.engine = number.unwrap_or(0.0).round().clamp(0.0, 1.0) as i32;
            }
            "closeToTray" => self.settings.close_to_tray = flag,
            "hotkeys" => self.settings.hotkeys = flag,
            "checkForUpdates" => self.settings.check_for_updates = flag,
            _ => {
                protocol::mark_rejected(format!("unknown setting: {}", key));
                log(&format!("unknown setting: {}", key));
                return;
            }
        }
        self.settings.save();
        self.emit_state();
    }

    /// The built-in room plays only with the "Classic" room preset; any other room preset
    /// or an impulse response uses the processing chain's room stage instead.
    /// Follows the room settings in effect (the defaults while they play).
    fn apply_builtin_room(&self) {
        let sound = self.sound();
        let amount = crate::dsp::room::builtin_room_amount(
            &sound.room,
            sound.room_percent,
            self.fx.ir_loaded(),
        );
        self.engine.render.set_room(amount);
    }

    /// Runs an `fx.` or `room.` command (see dsp/fx/control.rs and docs/dsp-and-room.md).
    fn handle_fx(&mut self, a: &Args) {
        if a.cmd() == "fx.audition" {
            self.audition_command(a);
            return;
        }
        let out = crate::dsp::fx::control::handle(
            &self.fx,
            &mut self.settings.processing,
            &mut self.settings.room,
            a,
        );
        if out.room_changed {
            self.apply_builtin_room();
        }
        if out.save {
            self.settings.save();
        }
        if let Some(e) = out.error {
            protocol::mark_rejected(e);
        }
    }

    /// Head tracking commands (see docs/head-tracking.md).
    fn tracking_command(&mut self, a: &Args) {
        match a.cmd().as_str() {
            "tracking.recenter" => {
                if self.engine.is_running() {
                    self.engine.pose.recenter();
                }
            }
            "tracking.snapshot" => emit("tracking", self.engine.pose.diagnostics().to_json()),
            "tracking.setConfig" => match crate::tracker::config::apply_command(
                &mut self.settings.tracking_config,
                &a.0,
            ) {
                Ok(changed) => {
                    if changed {
                        self.settings.save();
                        self.apply_pose_settings();
                    }
                    self.emit_state();
                }
                Err(e) => {
                    log(&e);
                    protocol::mark_rejected(e);
                    self.emit_state();
                }
            },
            other => log(&format!("unknown command: {}", other)),
        }
    }

    /// The game view's settings, and whether the files the smooth view needs are there.
    fn game_view_json(&self) -> Value {
        let mut v = self.settings.game_view.sanitized().to_json();
        v["clientInstalled"] = json!(crate::gameview::client_installed());
        v
    }

    fn apply_pose_settings(&self) {
        self.engine.pose.configure(
            self.settings.tracking,
            self.settings.auto_center,
            self.settings.prediction_ms / 1000.0,
        );
        self.engine.pose.set_tuning(&self.settings.tracking_config);
        self.tracking
            .store(self.settings.tracking, Ordering::Relaxed);
    }

    // ----------------------------------------------------------------- devices

    /// Lists devices on a worker thread (asking drivers about formats is slow) and applies
    /// the result on the command thread. A request made meanwhile runs once afterwards.
    fn refresh_devices(&mut self, force: bool) {
        if self.refreshing {
            self.refresh_again = true;
            return;
        }
        self.refreshing = true;
        if force {
            self.max_channels.clear();
        }
        let mut cache = self.max_channels.clone();
        let p = self.poster.clone();
        std::thread::spawn(move || {
            wasapi::com_init();
            let found = wasapi::list_outputs(&mut cache);
            p.post(move |a| {
                a.refreshing = false;
                a.max_channels.extend(cache);
                a.apply_devices(found);
                if std::mem::take(&mut a.refresh_again) {
                    a.refresh_devices(false);
                }
            });
        });
    }

    fn refresh_devices_now(&mut self, force: bool) {
        if force {
            self.max_channels.clear();
        }
        let found = wasapi::list_outputs(&mut self.max_channels);
        self.apply_devices(found);
    }

    fn apply_devices(&mut self, found: Vec<DeviceInfo>) {
        let channels_before = self.source.as_ref().map(|s| s.channels).unwrap_or(0);
        let source_before = self.source.as_ref().map(|s| s.id.clone());
        let output_before = self.output.as_ref().map(|d| d.id.clone());
        let source_wanted = self
            .settings
            .source_id
            .as_deref()
            .or(source_before.as_deref());
        let appeared = device_choice::just_appeared(&self.devices, &found);
        let (output, source) = device_choice::choose(
            &found,
            &appeared,
            Choice {
                saved_output: self.settings.output_id.as_deref(),
                picked_output: self.picked_output.as_deref(),
                current_output: output_before.as_deref(),
                source: source_wanted,
            },
        );
        let headphones_connected = output
            .as_ref()
            .filter(|d| d.kind.worn() && appeared.contains(&d.id.as_str()))
            .map(|d| d.id.clone());
        let output_changed =
            output.is_some() && output.as_ref().map(|d| &d.id) != output_before.as_ref();
        self.devices = found;
        self.output = output;
        self.source = source;
        if let Some(id) = headphones_connected {
            // Windows usually moves to them by itself: output_watch_tick undoes that.
            let now = self.born.elapsed().as_millis() as u64;
            self.output_watch.headphones_connected(now, &id);
            self.output_check = true;
        }

        if output_changed && (self.is_on || self.testing) {
            log(&format!(
                "output : now playing to {}",
                self.output.as_ref().map_or("", |d| d.name.as_str())
            ));
            self.restart_if_running();
        } else if output_changed
            && self.settings.spatial_on
            && self.recovery.on_device_back(Instant::now())
        {
            // Stopped for want of an output: this one will do.
            self.recovery_tick();
        } else if !self.engine.is_running() {
            if !self.is_on && !self.testing {
                self.update_idle_status();
            }
        } else if !self.testing
            && self.source.as_ref().map(|s| s.id.clone()) == source_before
            && self.source.as_ref().map(|s| s.channels).unwrap_or(0) != channels_before
        {
            // The capture device was reconfigured (stereo to 7.1, say): pick up the layout.
            self.restart_if_running();
        }
        self.emit_state();
    }

    fn select_output(&mut self, id: Option<String>) {
        let Some(device) = self
            .devices
            .iter()
            .find(|d| Some(&d.id) == id.as_ref())
            .cloned()
        else {
            return;
        };
        self.picked_output = Some(device.id.clone());
        self.settings.output_id = Some(device.id.clone());
        self.settings.save();
        if self.output.as_ref().map(|o| &o.id) == Some(&device.id) {
            return;
        }
        self.output = Some(device);
        self.restart_if_running();
        if !self.engine.is_running() {
            self.update_idle_status();
        }
        self.emit_state();
    }

    fn select_source(&mut self, id: Option<String>) {
        let Some(device) = self
            .devices
            .iter()
            .find(|d| Some(&d.id) == id.as_ref())
            .cloned()
        else {
            return;
        };
        if self.source.as_ref().map(|o| &o.id) == Some(&device.id) {
            return;
        }
        self.settings.source_id = Some(device.id.clone());
        self.source = Some(device);
        self.settings.save();
        self.restart_if_running();
        self.emit_state();
    }

    // ------------------------------------------------------------------ engine

    /// Turns live spatial audio on or off. Turning it on always replaces whatever is
    /// playing, the test sound included.
    fn set_spatial(&mut self, on: bool) {
        // The user decides now: any pending automatic restart is over.
        let was_recovering = self.recovery.is_recovering();
        self.recovery.cancel(Instant::now());
        // A new session (or none): an output kept in the last one is asked about again.
        self.output_watch_reset();
        if on {
            self.testing = false;
            self.is_on = true;
            self.settings.spatial_on = true;
            self.settings.save();
            self.start_session();
        } else {
            let was_on = self.is_on;
            self.is_on = false;
            self.settings.spatial_on = false;
            self.settings.save();
            if !self.testing {
                self.engine.stop();
            }
            if was_on || self.error.is_some() {
                self.restore_output();
            }
            if was_recovering {
                // The fault it was recovering from no longer matters once switched off.
                self.error = None;
            }
            if !self.engine.is_running() {
                self.update_idle_status();
            }
        }
        self.emit_state();
    }

    fn toggle_test_sound(&mut self) {
        self.calibration_interrupted();
        self.finder_interrupted();
        if self.testing {
            self.testing = false;
            self.engine.stop();
            self.update_idle_status();
        } else {
            // The test sound replaces live audio while it plays (or while it waits to be
            // restarted after a fault).
            let was_live = self.is_on || self.recovery.is_recovering();
            self.recovery.cancel(Instant::now());
            if was_live {
                self.is_on = false;
                self.settings.spatial_on = false;
                self.settings.save();
                self.restore_output();
            }
            self.testing = true;
            self.start_session();
        }
        self.emit_state();
    }

    /// Stops any running session (and waits for it), then starts the one the current
    /// state asks for.
    fn start_session(&mut self) {
        self.engine.stop();
        self.error = None;
        let demo_mask = match &self.source {
            // With a surround source the test sound visits every speaker; otherwise it stays
            // straight ahead, the clearest check of head tracking.
            Some(src) if self.testing && src.channels > 2 => {
                if src.channel_mask != 0 {
                    src.channel_mask
                } else if src.channels == 8 {
                    0x63F
                } else {
                    0x3F
                }
            }
            _ => 0,
        };
        self.speaker_test = self.speaker_test_next.take();
        let demo_mask = if self.testing {
            self.speaker_test.unwrap_or(demo_mask)
        } else {
            demo_mask
        };
        let options = EngineOptions {
            output_id: self.output.as_ref().map(|d| d.id.clone()),
            source_id: self.source.as_ref().map(|d| d.id.clone()),
            demo: self.testing,
            // The ear model in effect: the defaults' while "Use Soundstage defaults" is on.
            simple_model: !self.sound().measured_model,
            ear_profile: self.sound().ear_profile,
            latency: LatencyMode::from_index(self.settings.latency as i64),
            buffering: self.settings.buffering.clone(),
            demo_mask,
            ..Default::default()
        };
        let options = self.calibration_options(options);
        let options = self.finder_options(options);
        if options.output_id.is_none() {
            self.fail_or_wait("Choose your headphones first.", FaultReason::OutputMissing);
            return;
        }
        if !self.testing && options.source_id.is_none() {
            self.fail_or_wait(
                "Choose a device to capture first.",
                FaultReason::SourceMissing,
            );
            return;
        }
        self.set_status("Starting…", "idle");
        if !self.testing {
            self.route_output_to_source();
        }
        self.since_start = Instant::now();
        self.faults_this_session = 0;
        self.engine
            .bypass
            .store(self.direct_compare, Ordering::Relaxed);
        self.engine.start(options);
    }

    fn restart_if_running(&mut self) {
        if self.is_on || self.testing {
            self.start_session();
        }
    }

    fn on_engine_state_changed(&mut self) {
        if self.engine.is_running() && self.recovery.is_recovering() {
            self.recovery.on_running(Instant::now());
            self.error = None;
            log("recovery: audio is running again");
        }
        if !self.engine.is_running() && self.error.is_none() && !self.is_on && !self.testing {
            self.update_idle_status();
        }
        self.emit_state();
    }

    fn on_engine_faulted(&mut self, session: u64, mut fault: Fault) {
        if session != self.engine.session() {
            return; // an old session ending; not news
        }
        self.faults_this_session += 1;
        if self.faults_this_session > 1 {
            return;
        }
        // Changing a device's format in Windows invalidates its stream; name the real cause.
        if fault.reason == FaultReason::DeviceInvalidated
            && self.format_changed_recently(fault.side)
        {
            fault.reason = FaultReason::FormatChanged;
            fault.message = default_message(fault.reason, fault.side);
        }
        log(&format!(
            "engine fault: {} ({}, {})",
            fault.message,
            fault.reason.code(),
            fault.side.code()
        ));
        self.monitor.record_error(ErrorRecord {
            at_unix_ms: unix_ms(),
            session,
            reason: fault.reason.code(),
            side: fault.side.code(),
            message: fault.message.clone(),
            hresult: fault.hresult,
        });
        if self.is_on && self.settings.spatial_on && !self.testing {
            // Live audio stopped by itself: decide when to bring it back.
            let decision = self.recovery.on_fault(Instant::now(), fault.reason);
            self.apply_decision(decision, &fault.message);
        } else {
            self.fail(&fault.message);
        }
    }

    /// A device is missing when starting: live audio waits for it (it resumes when the
    /// device appears); the test sound just reports it.
    fn fail_or_wait(&mut self, message: &str, reason: FaultReason) {
        if self.is_on && self.settings.spatial_on && !self.testing {
            let decision = self.recovery.on_fault(Instant::now(), reason);
            self.apply_decision(decision, message);
        } else {
            self.fail(message);
        }
    }

    /// Acts on what the recovery logic decided after a fault or a failed restart.
    fn apply_decision(&mut self, decision: Decision, message: &str) {
        match decision {
            Decision::RetryAt(_) => {
                // Windows stays pointed at the capture device for now, so audio comes back
                // through the headphones the moment the session does.
                self.is_on = false;
                self.error = Some(message.to_string());
                self.set_status("Reconnecting…", "warn");
                self.emit_state();
            }
            Decision::GiveUp | Decision::Stop => {
                // Long outage, or one the user has to fix: give Windows back a real
                // device. spatial_on stays set, so it still resumes when the device returns.
                self.is_on = true; // so fail() restores the Windows output
                self.fail(message);
            }
        }
    }

    fn format_changed_recently(&self, side: Side) -> bool {
        let id = match side {
            Side::Output => self
                .output
                .as_ref()
                .map(|d| d.id.clone())
                .or_else(|| self.settings.output_id.clone()),
            Side::Source => self
                .source
                .as_ref()
                .map(|d| d.id.clone())
                .or_else(|| self.settings.source_id.clone()),
            Side::Engine => None,
        };
        id.and_then(|id| self.format_changes.get(&id))
            .map(|t| t.elapsed() < Duration::from_secs(3))
            .unwrap_or(false)
    }

    /// Four times a second: starts a restart when one is due. Never loops tightly: the
    /// recovery logic spaces attempts at least half a second apart (unless a device
    /// notification says the device is back).
    fn recovery_tick(&mut self) {
        let now = Instant::now();
        self.recovery.tick(now);
        if !self.recovery.due(now) {
            return;
        }
        if !self.settings.spatial_on || self.testing || self.is_on {
            self.recovery.cancel(now);
            return;
        }
        self.recovery.on_attempt(now);
        self.refresh_devices_now(false);
        let missing = if self.output.is_none() {
            Some(FaultReason::OutputMissing)
        } else if self.source.is_none() {
            Some(FaultReason::SourceMissing)
        } else {
            None
        };
        if let Some(reason) = missing {
            let decision = self.recovery.on_fault(now, reason);
            // After a fault, say what is missing now. Waiting since startup (left on last
            // time, devices not there yet) stays quiet: the idle status already says so,
            // and the device's return still resumes it after timed retries end.
            if self.error.is_some() {
                let message = default_message(
                    reason,
                    if reason == FaultReason::OutputMissing {
                        Side::Output
                    } else {
                        Side::Source
                    },
                );
                self.apply_decision(decision, &message);
            }
            return;
        }
        log("recovery: restarting audio");
        self.is_on = true;
        self.start_session();
        self.emit_state();
    }

    /// The user asked to try again now (also after automatic retries gave up).
    fn retry_now(&mut self) {
        if !self.settings.spatial_on || self.testing || self.engine.is_running() {
            return;
        }
        self.recovery.manual_retry(Instant::now());
        self.recovery_tick();
    }

    fn on_device_event(&mut self, e: DeviceEvent) {
        self.monitor.record_device_event(e.to_json());
        self.output_device_event(&e);
        if let DeviceEvent::FormatChanged { id } = &e {
            self.format_changes.insert(id.clone(), Instant::now());
        }
        // Keep the device list current (names, channel counts, devices coming and going).
        self.refresh_devices(false);
        let ids = [
            self.output
                .as_ref()
                .map(|d| d.id.clone())
                .or_else(|| self.settings.output_id.clone()),
            self.source
                .as_ref()
                .map(|d| d.id.clone())
                .or_else(|| self.settings.source_id.clone()),
        ];
        if ids.iter().flatten().any(|id| e.takes_away(id)) {
            log(&format!("device {}: {}", e.kind(), e.id().unwrap_or("")));
        }
        let back = ids.iter().flatten().any(|id| e.brings_back(id));
        if back
            && self.settings.spatial_on
            && !self.is_on
            && !self.testing
            && self.recovery.on_device_back(Instant::now())
        {
            log(&format!(
                "recovery: device {} ({}), trying now",
                e.kind(),
                e.id().unwrap_or("")
            ));
            self.recovery_tick();
        }
    }

    fn set_buffering(
        &mut self,
        queue: Option<f64>,
        max_queue: Option<f64>,
        output: Option<f64>,
        adaptive: Option<bool>,
    ) {
        let before = self.settings.buffering.clone();
        self.settings
            .buffering
            .apply(queue, max_queue, output, adaptive);
        if self.settings.buffering != before {
            self.settings.save();
            self.restart_if_running();
        }
        self.emit_state();
    }

    fn engine_state(&self) -> EngineState {
        if self.engine.is_running() {
            EngineState::Running
        } else if self.recovery.is_recovering() {
            EngineState::Recovering
        } else if self.error.is_some() {
            EngineState::Faulted
        } else if self.is_on || self.testing {
            EngineState::Starting
        } else {
            EngineState::Idle
        }
    }

    /// Once a second: rolls the audio counters up and, while audio runs or is being
    /// brought back, sends a diagnostics snapshot.
    fn diagnostics_tick(&mut self) {
        if let Some(v) = self.engine.view() {
            if v.running {
                self.monitor.roll(&v);
            }
        }
        if self.engine.is_running() || self.recovery.is_recovering() {
            self.emit_diagnostics();
        }
        // The Devices page's head tracking row: whether the sensor streams right now.
        let streaming = self.engine.is_running().then(|| {
            self.engine.pose.diagnostics().state
                == Some(crate::tracker::stats::TrackerState::Streaming)
        });
        self.headphones.note_head_tracking(streaming);
        // Headphone correction follows the headphones in use (and shows their sound mode).
        self.correction_refresh(false);
    }

    fn emit_diagnostics(&self) {
        emit("diagnostics", self.diagnostics_snapshot());
    }

    fn diagnostics_snapshot(&self) -> Value {
        let device = |id: Option<String>, name: Option<String>| -> Value {
            match id {
                Some(id) => json!({
                    "id": id,
                    "name": name.or_else(|| wasapi::device_name(&id)),
                    "state": wasapi::device_state(&id).map(|s| s.name()).unwrap_or("unknown"),
                }),
                None => Value::Null,
            }
        };
        let devices = json!({
            "output": device(self.output.as_ref().map(|d| d.id.clone()).or_else(|| self.settings.output_id.clone()), self.output.as_ref().map(|d| d.name.clone())),
            "source": device(self.source.as_ref().map(|d| d.id.clone()).or_else(|| self.settings.source_id.clone()), self.source.as_ref().map(|d| d.name.clone())),
            "windowsDefaultId": wasapi::default_render_id(),
            "notifications": self.watcher.is_some(),
        });
        let view = self.engine.view();
        self.monitor.snapshot(
            self.engine_state(),
            view.as_ref(),
            self.recovery.to_json(Instant::now()),
            devices,
        )
    }

    fn fail(&mut self, message: &str) {
        self.testing = false;
        if self.is_on {
            // spatial_on stays set, so it resumes by itself when the headphones return.
            self.is_on = false;
            self.restore_output();
        }
        self.error = Some(message.to_string());
        self.set_status("Stopped", "error");
        self.emit_state();
    }

    fn fix_tracker(&mut self) {
        if self.is_fixing {
            return;
        }
        self.is_fixing = true;
        self.emit_state();
        let p = self.poster.clone();
        std::thread::spawn(move || {
            let code = crate::tracker::repair();
            p.post(move |a| {
                a.is_fixing = false;
                if code == 5 {
                    a.error = Some("The tracker repair needs administrator permission, and Windows did not get it.".into());
                } else if code != 0 {
                    a.error = Some("The tracker repair did not finish. Check that the headphones are connected.".into());
                }
                a.restart_if_running();
                a.emit_state();
            });
        });
    }

    // ---------------------------------------------------------- Windows output

    fn route_output_to_source(&mut self) {
        self.route_output(output_route::Why::Start);
    }

    /// Points Windows at the capture device. `why` decides what is remembered to restore
    /// later (output_route::remember_for). On a start, an output the user chose to keep in
    /// this session, or one a showing notice asks about, is left alone, so a restart never
    /// decides for them.
    fn route_output(&mut self, why: output_route::Why) {
        let Some(source) = self.source.as_ref().map(|s| s.id.clone()) else {
            return;
        };
        if !self.settings.auto_switch_output {
            return;
        }
        let current = wasapi::default_render_id();
        if current.as_deref() == Some(source.as_str()) {
            self.routed_output = Some(source);
            return;
        }
        if why == output_route::Why::Start && self.output_left_to_user(current.as_deref()) {
            return;
        }
        if let Some(c) =
            output_route::remember_for(why, current.as_deref(), self.routed_output.as_deref())
        {
            self.settings.previous_output_id = Some(c);
            self.settings.save();
        }
        if wasapi::set_default_render(&source) {
            self.routed_output = Some(source);
        }
    }

    /// If Windows is still pointed at the capture device, send it back to what it played
    /// to before Soundstage switched it, or to the headphones (else any real device) if that
    /// is gone. A switch made
    /// earlier is undone even if the setting has been turned off since.
    fn restore_output(&mut self) {
        let routed = self.routed_output.take();
        let candidates = output_route::restore_candidates(&output_route::Restore {
            current: wasapi::default_render_id().as_deref(),
            routed: routed.as_deref(),
            source: self
                .source
                .as_ref()
                .map(|s| s.id.as_str())
                .or(self.settings.source_id.as_deref()),
            auto_switch: self.settings.auto_switch_output,
            previous: self.settings.previous_output_id.as_deref(),
            headphones: self
                .output
                .as_ref()
                .map(|o| o.id.as_str())
                .or(self.settings.output_id.as_deref()),
            others: self
                .devices
                .iter()
                .filter(|d| d.kind != DeviceKind::Virtual && !d.name.contains("Steam Streaming"))
                .map(|d| d.id.as_str())
                .collect(),
        });
        for id in &candidates {
            // Headphones remembered as the last output may be gone by now.
            if wasapi::device_state(id) == Some(DeviceState::Active)
                && wasapi::set_default_render(id)
            {
                return;
            }
        }
    }

    fn shutdown(&mut self) {
        self.timers_stop.store(true, Ordering::SeqCst);
        // It lets go of a key it holds before it ends.
        if let Some(t) = self.game_view_thread.take() {
            let _ = t.join();
        }
        self.headphones.shutdown();
        // Undo a solo's mutes and stop separate app captures.
        self.mixer.shutdown(&mut self.settings.mixer);
        // Leave Windows playing to a real device, not to a capture device nobody reads
        // (also while waiting to restart after a fault).
        if self.is_on || self.recovery.is_recovering() {
            self.restore_output();
        }
        self.watcher = None;
        self.settings.save();
        self.engine.stop();
        emit("bye", Value::Null);
        self.done = true;
    }

    // ------------------------------------------------------------------ status

    fn update_idle_status(&mut self) {
        if self.error.is_some() {
            return;
        }
        if self.output.is_none() {
            self.set_status("Headphones not connected", "warn");
        } else {
            self.set_status("Off", "idle");
        }
    }

    fn set_status(&mut self, text: &str, kind: &'static str) {
        self.status_text = text.to_string();
        self.status_kind = kind;
    }

    /// Five times a second: the status line while running.
    fn update_running_status(&mut self) {
        if !self.engine.is_running() {
            if self.tracker_missing || self.tracker_blocked {
                self.tracker_missing = false;
                self.tracker_blocked = false;
                self.emit_state();
            }
            return;
        }
        let no_samples = self.settings.tracking && self.engine.tracker_rate() < 1.0;
        let blocked = no_samples && crate::tracker::sensor_blocked();
        let missing = blocked || no_samples && self.since_start.elapsed().as_secs_f64() > 3.0;
        let (text, kind) = if self.testing {
            ("Playing test sound", "ok")
        } else if blocked {
            ("On · head tracker needs a repair", "warn")
        } else if missing {
            ("On · no head tracking", "warn")
        } else if no_samples {
            ("On · looking for head tracker", "ok")
        } else if !self.settings.tracking {
            ("On · head tracking off", "ok")
        } else {
            ("On · head tracking active", "ok")
        };
        if text != self.status_text
            || kind != self.status_kind
            || missing != self.tracker_missing
            || blocked != self.tracker_blocked
        {
            self.tracker_missing = missing;
            self.tracker_blocked = blocked;
            self.set_status(text, kind);
            self.emit_state();
        }
    }

    fn emit_state(&self) {
        let layout = if self.engine.is_running() {
            self.engine.layout()
        } else {
            self.idle_layout()
        };
        let src = self.source.as_ref();
        emit(
            "state",
            json!({
                "version": update::current(),
                "engine": "rust",
                "isOn": self.is_on,
                "isRunning": self.engine.is_running(),
                "testing": self.testing,
                "audition": self.audition.as_ref().map(|_| if self.finder_music_playing() { "music" } else { "live" }),
                "directCompare": self.direct_compare,
                "isFixing": self.is_fixing,
                "engineState": self.engine_state().name(),
                "recovering": self.recovery.is_recovering(),
                "trackerMissing": self.tracker_missing,
                "trackerBlocked": self.tracker_blocked,
                "statusText": self.status_text,
                "statusKind": self.status_kind,
                "error": self.error,
                "devices": self.devices.iter().map(|d| json!({
                    "id": d.id, "name": d.name, "channels": d.channels, "maxChannels": d.max_channels, "sampleRate": d.sample_rate, "kind": d.kind.name()
                })).collect::<Vec<_>>(),
                "outputId": self.output.as_ref().map(|d| d.id.clone()),
                "sourceId": src.map(|d| d.id.clone()),
                "sourceLayoutText": source_layout_text(src),
                "canSetUpSurround": src.map(|s| s.max_channels > s.channels).unwrap_or(false),
                "noVirtualDevice": !looks_virtual(src),
                "sourceHint": self.source_hint(src),
                "layout": layout.map(|l| json!({ "names": l.names, "azimuth": l.azimuth, "isLfe": l.is_lfe })),
                "update": self.update.as_ref().map(|(v, u)| json!({ "version": v, "url": u })),
                "earProfiles": crate::dsp::hrtf_set::profiles().iter().map(|p| p.summary_json()).collect::<Vec<_>>(),
                "spatial": self.spatial_state(),
                "autoProfile": self.auto.status_json(&self.settings.auto_profiles),
                "useDefaults": super::use_defaults::state_json(&self.settings),
                "outputNotice": self.output_notice_json(),
                "settings": {
                    "tracking": self.settings.tracking,
                    "autoCenter": self.settings.auto_center,
                    "predictionMs": self.settings.prediction_ms,
                    "measuredModel": self.settings.measured_model,
                    "earProfile": self.settings.ear_profile,
                    "roomPercent": self.settings.room_percent,
                    "matchDirect": self.settings.match_direct,
                    "autoSwitchOutput": self.settings.auto_switch_output,
                    "closeToTray": self.settings.close_to_tray,
                    "hotkeys": self.settings.hotkeys,
                    "checkForUpdates": self.settings.check_for_updates,
                    "latency": self.settings.latency.clamp(0, 2),
                    "engine": self.settings.engine.clamp(0, 1),
                    "trackingConfig": self.settings.tracking_config.sanitized().to_json(),
                    "gameView": self.game_view_json(),
                    "buffering": {
                        "queueMs": self.settings.buffering.queue_ms,
                        "maxQueueMs": self.settings.buffering.max_queue_ms,
                        "outputMs": self.settings.buffering.output_ms,
                        "adaptive": self.settings.buffering.adaptive,
                    },
                },
            }),
        );
    }

    fn idle_layout(&self) -> Option<SpeakerLayout> {
        self.source
            .as_ref()
            .filter(|s| s.channels > 0)
            .map(|s| SpeakerLayout::from_mask(s.channels, s.channel_mask))
    }

    fn source_hint(&self, s: Option<&DeviceInfo>) -> String {
        match s {
            None => "Pick a virtual audio device to capture. Apps play to it and Soundstage sends the spatial mix to your headphones.".into(),
            Some(s) if self.settings.auto_switch_output => format!(
                "While spatial audio is on, Soundstage makes “{}” the Windows output and switches back when you turn it off.",
                s.name
            ),
            Some(s) => format!("In Windows sound settings, choose “{}” as the output device. Soundstage sends the spatial mix to your headphones.", s.name),
        }
    }
}

/// Keeps the `current` device when a profile's `wanted` one cannot be used, and returns the
/// note to show; a profile that names no device keeps the current one without a note.
fn keep_if_missing(
    wanted: &mut Option<String>,
    current: &Option<String>,
    usable: impl Fn(&str) -> bool,
    note: &str,
) -> Option<String> {
    if wanted == current || wanted.as_deref().is_some_and(usable) {
        return None;
    }
    let named = wanted.is_some();
    *wanted = current.clone();
    named.then(|| note.to_string())
}

/// What `hello` answers with, and the `engineInfo` event.
fn engine_info(client: Option<String>, client_protocol: u32) -> Value {
    json!({
        "protocol": protocol::PROTOCOL,
        "minProtocol": protocol::MIN_PROTOCOL,
        "engine": "rust",
        "version": update::current(),
        "capabilities": protocol::capabilities(),
        "schemaVersion": super::settings::SCHEMA_VERSION,
        "client": client,
        "clientProtocol": client_protocol,
    })
}

fn source_layout_text(s: Option<&DeviceInfo>) -> String {
    let Some(s) = s.filter(|s| s.channels > 0) else {
        return String::new();
    };
    let now = layout_name(s.channels);
    if s.max_channels > s.channels {
        format!(
            "Set to {}. This device can do {}, which gives games and films real surround positions.",
            now,
            layout_name(s.max_channels)
        )
    } else {
        format!("Set to {}.", now)
    }
}

fn looks_virtual(s: Option<&DeviceInfo>) -> bool {
    s.map(|s| wasapi::looks_virtual_name(&s.name))
        .unwrap_or(false)
}

fn emit_status(engine: &EngineHost, tracking: &AtomicBool) {
    let s = engine.status();
    emit(
        "status",
        json!({
            "running": s.running,
            "yaw": s.yaw,
            "pitch": s.pitch,
            "roll": s.roll,
            "trackerRate": s.tracker_rate,
            "tracked": s.running && tracking.load(Ordering::Relaxed) && s.tracker_rate >= 1.0,
            "inputDb": s.input_db,
            "outputDb": s.output_db,
            "peaks": s.channel_peaks,
            "bufferMs": s.buffer_ms,
            "underruns": s.underruns,
            "latencyMs": s.latency_ms,
            "latency": s.latency.to_json(),
            "targetMs": s.target_ms,
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::keep_if_missing;

    #[test]
    fn only_a_device_the_profile_names_is_reported_missing() {
        let current = Some("spk".to_string());
        let apply = |wanted: Option<&str>| {
            let mut id = wanted.map(str::to_string);
            let note = keep_if_missing(&mut id, &current, |id| id == "buds", "missing");
            (id.unwrap_or_default(), note.is_some())
        };
        assert_eq!(apply(None), ("spk".into(), false));
        assert_eq!(apply(Some("gone")), ("spk".into(), true));
        assert_eq!(apply(Some("buds")), ("buds".into(), false));
        assert_eq!(apply(Some("spk")), ("spk".into(), false));
    }
}

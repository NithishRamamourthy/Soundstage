//! The Headphones and Devices pages' logic: finds and connects to the chosen headset,
//! reports its settings to the app and sends changes back. All Bluetooth traffic happens
//! on one worker thread, in order; the app debounces sliders before sending.
//!
//! The headset is reached through the hardware abstraction (hal/), so this file knows no
//! vendor protocol. `hp.*` commands and the `headphones` event are unchanged; controls the
//! connected model has not been verified for are refused with an `error` event unless the
//! user allowed unverified controls (docs/hardware-abstraction.md).

use super::protocol::{emit, log, Args};
use crate::hal::alerts::BatteryAlerts;
use crate::hal::capabilities::{self, Capability};
use crate::hal::models::{self, Feature, Model};
use crate::hal::presets::{self, DevicesConfig, PresetValues, Step};
use crate::hal::registry::{self, Candidate, Selection};
use crate::hal::{DeviceCallbacks, DeviceSnapshot, HeadphoneDevice, ListeningMode, NoiseMode};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const BLUETOOTH_OFF: &str = "Bluetooth is off or not available on this PC. Turn it on in Windows Settings, or use wired headphones.";

type Work = Box<dyn FnOnce(&Inner) + Send>;

/// The connected headset and the paired device it was found as.
#[derive(Clone)]
struct Active {
    device: Arc<dyn HeadphoneDevice>,
    candidate: Candidate,
}

impl Active {
    fn model(&self, snapshot: &DeviceSnapshot) -> Model {
        models::identify(snapshot.model.as_deref(), Some(&self.candidate.name))
    }
}

struct Inner {
    device: Mutex<Option<Active>>,
    connecting: AtomicBool,
    status: Mutex<String>,
    stopped: AtomicBool,
    queue: Mutex<Option<Sender<Work>>>,
    /// A copy of the persisted `Devices` settings; the command thread owns the original
    /// and pushes changes with `set_config`.
    config: Mutex<DevicesConfig>,
    /// The paired devices found last.
    candidates: Mutex<Vec<Candidate>>,
    /// The connected audio device found last that no backend exists for.
    audio_only: Mutex<Option<String>>,
    /// The `headphones` and `devices` events sent last, so the poll repeats nothing.
    sent: Mutex<(Value, Value)>,
    /// Low-battery alert state and the device it belongs to.
    alerts: Mutex<(Option<String>, BatteryAlerts)>,
    /// Whether the head tracker streams from a sensor (None while audio is off).
    head_tracking: Mutex<Option<bool>>,
}

/// A handle that may be cloned to any thread.
#[derive(Clone)]
pub struct HeadphonesService {
    inner: Arc<Inner>,
}

fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or("");
    if line.chars().count() > 160 {
        format!("{}…", line.chars().take(160).collect::<String>())
    } else {
        line.to_string()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The `headphones` event for a connected headset (its format predates the hardware
/// abstraction and must not change: the Headphones page reads it). Sony's "not reported"
/// values are -1 and "" in it.
fn headphones_json(status: &str, s: &DeviceSnapshot, fallback_name: &str) -> Value {
    json!({
        "connected": true,
        "connecting": false,
        "status": status,
        "model": s.model.clone().unwrap_or_else(|| fallback_name.into()),
        "firmware": s.firmware,
        "battery": s.battery.unwrap_or(-1),
        "charging": s.charging,
        "codec": s.codec.clone().unwrap_or_default(),
        "noise": {
            "supported": s.noise.supported,
            "mode": s.noise.mode.code(),
            "ambientLevel": s.noise.ambient_level,
            "focusOnVoice": s.noise.focus_on_voice,
            "autoAmbientSupported": s.noise.auto_ambient_supported,
            "autoAmbient": s.noise.auto_ambient,
        },
        "eq": {
            "supported": s.eq.supported,
            "preset": s.eq.preset,
            "bands": s.eq.bands,
            "centre": s.eq.centre,
            "presets": s.eq.presets.iter().map(|p| json!({ "value": p.value, "name": p.name })).collect::<Vec<_>>(),
        },
        "speakToChat": s.speak_to_chat,
        "dsee": s.dsee,
        "pauseWhenRemoved": s.pause_when_removed,
        "priority": s.connection_priority.unwrap_or(-1),
        "autoPowerOff": s.auto_power_off.unwrap_or(-1),
        "autoPowerOffOptions": s.auto_power_off_options,
        "volume": s.volume.unwrap_or(-1),
        "switches": s.switches.iter().filter_map(|w| match (&w.name, w.on) {
            (Some(n), Some(on)) => Some(json!({ "slot": w.slot as i32, "name": n, "on": on })),
            _ => None,
        }).collect::<Vec<_>>(),
        "listening": s.listening.as_ref().map(|l| json!({
            "mode": l.mode.code(),
            "roomSize": l.room_size,
            "backgroundMusic": l.background_music,
            "cinema": l.cinema,
        })),
        "noiseButton": s.noise_button,
        "voiceAssistant": s.voice_assistant.as_ref().map(|v| json!({
            "value": v.value,
            "available": v.available,
            "options": v.options.iter().map(|(v, n)| json!({ "value": v, "name": n })).collect::<Vec<_>>(),
        })),
    })
}

impl Default for HeadphonesService {
    fn default() -> Self {
        Self::new()
    }
}

impl HeadphonesService {
    pub fn new() -> Self {
        let config = DevicesConfig::default();
        let alerts = BatteryAlerts::new(config.battery_alerts, &config.battery_thresholds);
        HeadphonesService {
            inner: Arc::new(Inner {
                device: Mutex::new(None),
                connecting: AtomicBool::new(false),
                status: Mutex::new("Looking for headphones…".into()),
                stopped: AtomicBool::new(false),
                queue: Mutex::new(None),
                config: Mutex::new(config),
                candidates: Mutex::new(Vec::new()),
                audio_only: Mutex::new(None),
                sent: Mutex::new((Value::Null, Value::Null)),
                alerts: Mutex::new((None, alerts)),
                head_tracking: Mutex::new(None),
            }),
        }
    }

    pub fn start(&self) {
        let mut q = lock(&self.inner.queue);
        if q.is_some() {
            return;
        }
        let (tx, rx) = channel::<Work>();
        *q = Some(tx);
        drop(q);
        let inner = self.inner.clone();
        let _ = std::thread::Builder::new()
            .name("headphones".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&inner)))
                        .is_err()
                    {
                        log("headphones: a command failed");
                    }
                }
            });
        self.try_connect();
        // Reconnect when the headphones come back, and keep the battery reading fresh.
        let me = self.clone();
        let _ = std::thread::Builder::new()
            .name("headphones-timer".into())
            .spawn(move || {
                let mut ticks = 0u32;
                loop {
                    std::thread::sleep(Duration::from_secs(5));
                    if me.inner.stopped.load(Ordering::Relaxed) {
                        break;
                    }
                    let connected = me.inner.device.lock().map(|d| d.is_some()).unwrap_or(false);
                    if !connected {
                        me.try_connect();
                    } else {
                        ticks += 1;
                        if ticks % 12 == 0 {
                            me.act(None, |d| {
                                d.refresh_battery();
                                true
                            });
                        }
                    }
                }
            });
    }

    fn queue(&self, job: impl FnOnce(&Inner) + Send + 'static) {
        if let Some(tx) = lock(&self.inner.queue).as_ref() {
            let _ = tx.send(Box::new(job));
        }
    }

    /// Lists the paired devices a backend exists for (Windows Bluetooth records; quick, no
    /// radio traffic) and remembers them.
    pub fn discover(&self) -> Vec<Candidate> {
        let paired = crate::bt::paired_devices();
        let list = registry::candidates(&paired);
        *lock(&self.inner.audio_only) =
            registry::audio_only(&paired).filter(|_| crate::bt::radio_available());
        *lock(&self.inner.candidates) = list.clone();
        list
    }

    fn try_connect(&self) {
        if self.inner.connecting.load(Ordering::SeqCst)
            || self
                .inner
                .device
                .lock()
                .map(|d| d.is_some())
                .unwrap_or(false)
        {
            return;
        }
        self.inner.connecting.store(true, Ordering::SeqCst);
        let me = self.clone();
        self.queue(move |inner| {
            let set_status = |s: String| *lock(&inner.status) = s;
            let list = me.discover();
            let selection = Selection::from_setting(lock(&inner.config).selected.as_deref());
            let audio_only = lock(&inner.audio_only).clone();
            match registry::choose(&list, &selection, audio_only.as_deref()) {
                Err(_) if !crate::bt::radio_available() => set_status(BLUETOOTH_OFF.into()),
                Err(why) => set_status(why),
                Ok(found) => {
                    let (m1, m2) = (me.clone(), me.clone());
                    let callbacks = DeviceCallbacks {
                        changed: Box::new(move || m1.emit_state()),
                        disconnected: Box::new(move || {
                            let m = m2.clone();
                            m2.queue(move |_| m.on_disconnected());
                        }),
                        trace: Box::new(|_t| {}),
                    };
                    match crate::hal::connect(found, callbacks) {
                        Ok(device) => {
                            let s = device.snapshot();
                            log(&format!(
                                "headphones: controls connected ({}, firmware {}); answered: battery {}, noise control {}, equaliser {}",
                                s.model.as_deref().unwrap_or("model not reported"),
                                s.firmware.as_deref().unwrap_or("not reported"),
                                s.battery.is_some(),
                                s.noise.supported,
                                s.eq.supported
                            ));
                            let mut alerts = lock(&inner.alerts);
                            if alerts.0.as_deref() != Some(found.id.as_str()) {
                                alerts.0 = Some(found.id.clone());
                                alerts.1.reset();
                            }
                            drop(alerts);
                            *lock(&inner.device) = Some(Active {
                                device,
                                candidate: found.clone(),
                            });
                            set_status("Connected".into());
                        }
                        Err(e) => {
                            let status = format!("{}: {}", found.name, first_line(&e));
                            // Tried again every 5 s: log a reason once.
                            if *lock(&inner.status) != status {
                                log(&format!("headphones: {}", status));
                            }
                            set_status(status);
                        }
                    }
                }
            }
            inner.connecting.store(false, Ordering::SeqCst);
            let now = (me.headphones_event(), me.devices_json());
            if *lock(&inner.sent) != now {
                me.emit_state();
            }
        });
    }

    fn on_disconnected(&self) {
        let old = lock(&self.inner.device).take();
        if let Some(a) = old {
            a.device.close();
            *lock(&self.inner.status) = "Headphones disconnected.".into();
            self.emit_state();
        }
    }

    /// Queues a command for the connected headphones; the state they report back
    /// afterwards is sent to the app. With `feature`, the command is refused (with an
    /// `error` event) when that feature is not enabled for the connected model.
    fn act(
        &self,
        feature: Option<Feature>,
        action: impl FnOnce(&dyn HeadphoneDevice) -> bool + Send + 'static,
    ) {
        let me = self.clone();
        self.queue(move |inner| {
            let active = lock(&inner.device).clone();
            let Some(active) = active else { return };
            if let Some(f) = feature {
                let allow = lock(&inner.config).allow_unverified;
                let model = active.model(&active.device.snapshot());
                if let Err(refused) = capabilities::check(&model, f, allow) {
                    log(&format!("headphones: refused {}: {}", f.id(), refused.message));
                    emit("error", json!({ "message": refused.message, "code": refused.code, "feature": f.id() }));
                    return;
                }
            }
            if !action(active.device.as_ref()) {
                emit("error", json!({ "message": "The headphones did not accept that change." }));
            }
            me.emit_state();
        });
    }

    pub fn handle(&self, a: &Args) {
        let cmd = a.cmd();
        let feature = capabilities::feature_of_command(&cmd);
        match cmd.as_str() {
            "hp.connect" => {
                self.try_connect();
                // The user asked: answer even when nothing changed.
                let me = self.clone();
                self.queue(move |_| me.emit_state());
            }
            "hp.noise" => {
                let mode = NoiseMode::from_code(a.str("mode").as_deref());
                let level = a.int_or("ambientLevel", 10);
                let (voice, auto) = (
                    a.bool_or("focusOnVoice", false),
                    a.bool_or("autoAmbient", false),
                );
                self.act(feature, move |d| d.set_noise(mode, level, voice, auto));
            }
            "hp.toggleNoise" => self.act(feature, |d| {
                let s = d.snapshot().noise;
                if !s.supported {
                    return true;
                }
                let next = if s.mode == NoiseMode::NoiseCancelling {
                    NoiseMode::Ambient
                } else {
                    NoiseMode::NoiseCancelling
                };
                d.set_noise(next, s.ambient_level, s.focus_on_voice, s.auto_ambient)
            }),
            "hp.setNoiseMode" => {
                let mode = NoiseMode::from_code(a.str("mode").as_deref());
                self.act(feature, move |d| {
                    let s = d.snapshot().noise;
                    !s.supported
                        || d.set_noise(mode, s.ambient_level, s.focus_on_voice, s.auto_ambient)
                });
            }
            "hp.eqPreset" => {
                let v = a.int_or("value", 0);
                self.act(feature, move |d| d.set_eq_preset(v));
            }
            "hp.eqBands" => {
                let steps = a.ints("steps");
                if !steps.is_empty() {
                    self.act(feature, move |d| d.set_eq_bands(&steps));
                }
            }
            "hp.speakToChat" => {
                let on = a.bool_or("on", false);
                self.act(feature, move |d| d.set_speak_to_chat(on));
            }
            "hp.dsee" => {
                let on = a.bool_or("on", false);
                self.act(feature, move |d| d.set_dsee(on));
            }
            "hp.pauseWhenRemoved" => {
                let on = a.bool_or("on", false);
                self.act(feature, move |d| d.set_pause_when_removed(on));
            }
            "hp.priority" => {
                let v = a.int_or("value", 0);
                self.act(feature, move |d| d.set_connection_priority(v));
            }
            "hp.autoPowerOff" => {
                let v = a.int_or("value", 0);
                self.act(feature, move |d| d.set_auto_power_off(v));
            }
            "hp.volume" => {
                let v = a.int_or("value", 0);
                self.act(feature, move |d| d.set_volume(v));
            }
            "hp.switch" => {
                let slot = a.int_or("slot", 0);
                let on = a.bool_or("on", false);
                if (0xD1..=0xD4).contains(&slot) {
                    self.act(feature, move |d| d.set_switch(slot as u8, on));
                }
            }
            "hp.listeningMode" => {
                let room = a.num("roomSize").map(|v| v.round() as i32);
                if let Some(mode) = ListeningMode::from_code(a.str("mode").as_deref()) {
                    self.act(feature, move |d| d.set_listening_mode(mode, room));
                }
            }
            "hp.noiseButton" => {
                let v = a.int_or("value", 0);
                self.act(feature, move |d| d.set_noise_button(v));
            }
            "hp.voiceAssistant" => {
                let v = a.int_or("value", 0);
                self.act(feature, move |d| d.set_voice_assistant(v));
            }
            // The app asks the user to confirm before it sends this.
            "hp.powerOff" => self.act(feature, |d| d.power_off()),
            other => log(&format!("unknown command: {}", other)),
        }
    }

    /// The `headphones` event's data.
    fn headphones_event(&self) -> Value {
        let active = lock(&self.inner.device).clone();
        let status = lock(&self.inner.status).clone();
        match active {
            Some(a) => headphones_json(&status, &a.device.snapshot(), a.device.fallback_name()),
            None => json!({
                "connected": false,
                "connecting": self.inner.connecting.load(Ordering::SeqCst),
                "status": status,
                "audioOnly": *lock(&self.inner.audio_only),
            }),
        }
    }

    pub fn emit_state(&self) {
        let event = self.headphones_event();
        emit("headphones", event.clone());
        lock(&self.inner.sent).0 = event;
        let active = lock(&self.inner.device).clone();
        if let Some(active) = active {
            self.check_battery(&active, &active.device.snapshot());
        }
        self.emit_devices();
    }

    /// Raises a `devices.batteryAlert` event once per threshold crossing, only when the
    /// battery reading is a supported (or allowed) feature on this model.
    fn check_battery(&self, active: &Active, s: &DeviceSnapshot) {
        let Some(level) = s.battery else { return };
        let allow = lock(&self.inner.config).allow_unverified;
        if capabilities::gate(&active.model(s), Feature::Battery, allow).is_err() {
            return;
        }
        let hit = lock(&self.inner.alerts).1.update(level, s.charging);
        if let Some(threshold) = hit {
            emit(
                "devices.batteryAlert",
                json!({
                    "deviceId": active.candidate.id,
                    "name": s.model.clone().unwrap_or_else(|| active.candidate.name.clone()),
                    "level": level,
                    "threshold": threshold,
                    "message": format!("Headphone battery is at {}%.", level),
                }),
            );
        }
    }

    // ------------------------------------------------------------ device management

    /// Takes the persisted `Devices` settings (at startup and after every change).
    pub fn set_config(&self, config: &DevicesConfig) {
        lock(&self.inner.alerts)
            .1
            .configure(config.battery_alerts, &config.battery_thresholds);
        let reselect = {
            let mut c = lock(&self.inner.config);
            let changed = c.selected != config.selected;
            *c = config.clone();
            changed
        };
        if reselect && lock(&self.inner.queue).is_some() {
            self.reconnect_to_selection();
        }
    }

    /// After the selection changed: drops a connection to another device and connects to
    /// the chosen one.
    fn reconnect_to_selection(&self) {
        let me = self.clone();
        self.queue(move |inner| {
            let selection = Selection::from_setting(lock(&inner.config).selected.as_deref());
            let active_id = lock(&inner.device).as_ref().map(|a| a.candidate.id.clone());
            let keep = match (&selection, &active_id) {
                (_, None) => false,
                (Selection::Auto, Some(_)) => true,
                (Selection::Device(id), Some(a)) => id == a,
            };
            if !keep {
                if let Some(a) = lock(&inner.device).take() {
                    a.device.close();
                }
                me.try_connect();
            }
        });
    }

    /// Records whether the head tracker streams from a sensor; re-sends the device list
    /// when that changes.
    pub fn note_head_tracking(&self, streaming: Option<bool>) {
        let changed = {
            let mut h = lock(&self.inner.head_tracking);
            let changed = *h != streaming;
            *h = streaming;
            changed
        };
        if changed {
            self.emit_devices();
        }
    }

    /// The connected device: its paired record, what it reported, and its model.
    pub fn active(&self) -> Option<(Candidate, DeviceSnapshot, Model)> {
        let a = lock(&self.inner.device).clone()?;
        let s = a.device.snapshot();
        let m = a.model(&s);
        Some((a.candidate.clone(), s, m))
    }

    /// The capability table for the connected device, or for the selected (or first)
    /// paired one when nothing is connected.
    pub fn capabilities(&self) -> (Model, Vec<Capability>) {
        let config = lock(&self.inner.config).clone();
        let ht = *lock(&self.inner.head_tracking);
        if let Some((_, s, m)) = self.active() {
            let caps = capabilities::resolve(&m, Some(&s), ht, config.allow_unverified);
            return (m, caps);
        }
        let candidates = lock(&self.inner.candidates).clone();
        let model = match Selection::from_setting(config.selected.as_deref()) {
            Selection::Device(id) => candidates
                .iter()
                .find(|c| c.id == id)
                .map(|c| c.model.clone()),
            Selection::Auto => candidates.first().map(|c| c.model.clone()),
        }
        .unwrap_or(Model::Unknown);
        let caps = capabilities::resolve(&model, None, ht, config.allow_unverified);
        (model, caps)
    }

    pub fn capabilities_json(&self) -> Value {
        let (model, caps) = self.capabilities();
        json!({
            "model": model.id(),
            "modelInTable": model.in_table(),
            "capabilities": caps.iter().map(Capability::to_json).collect::<Vec<_>>(),
        })
    }

    /// What applying a preset will send; queues the commands on the Bluetooth thread.
    pub fn apply_preset(&self, values: &PresetValues) -> Result<(usize, Vec<String>), String> {
        let Some((_, snapshot, _)) = self.active() else {
            return Err("Connect the headphones first.".into());
        };
        let (_, caps) = self.capabilities();
        let (steps, skipped) = presets::plan(values, &caps, &snapshot);
        let count = steps.len();
        if count > 0 {
            self.act(None, move |d| {
                let mut ok = true;
                for step in &steps {
                    ok &= match step {
                        Step::Noise {
                            mode,
                            ambient_level,
                            focus_on_voice,
                            auto_ambient,
                        } => d.set_noise(*mode, *ambient_level, *focus_on_voice, *auto_ambient),
                        Step::EqPreset(p) => d.set_eq_preset(*p),
                        Step::EqBands(b) => d.set_eq_bands(b),
                        Step::Dsee(v) => d.set_dsee(*v),
                        Step::SpeakToChat(v) => d.set_speak_to_chat(*v),
                        Step::PauseWhenRemoved(v) => d.set_pause_when_removed(*v),
                        Step::AutoPowerOff(v) => d.set_auto_power_off(*v),
                        Step::ConnectionPriority(v) => d.set_connection_priority(*v),
                    };
                }
                ok
            });
        }
        Ok((count, skipped))
    }

    /// The `devices` event: paired devices, the selection, the connected device, its
    /// capability table, battery alert settings and its presets.
    pub fn devices_json(&self) -> Value {
        let config = lock(&self.inner.config).clone();
        let candidates = lock(&self.inner.candidates).clone();
        let active = self.active();
        let vendor = lock(&self.inner.device).as_ref().map(|a| a.device.vendor());
        let active_id = active.as_ref().map(|(c, _, _)| c.id.clone());
        let selection = Selection::from_setting(config.selected.as_deref());
        let list: Vec<Value> = candidates
            .iter()
            .map(|c| {
                json!({
                    "id": c.id,
                    "name": c.name,
                    "vendor": c.vendor.code(),
                    "model": c.model.id(),
                    "modelInTable": c.model.in_table(),
                    "connected": c.connected,
                    "active": active_id.as_deref() == Some(c.id.as_str()),
                    "selected": selection == Selection::Device(c.id.clone()),
                    "address": registry::short_address(c.address),
                })
            })
            .collect();
        let status = lock(&self.inner.status).clone();
        let current = active.as_ref().map(|(c, s, m)| {
            json!({
                "id": c.id,
                "name": c.name,
                "vendor": vendor,
                "model": m.id(),
                "reportedModel": s.model,
                "firmware": s.firmware,
                "codec": s.codec,
                "codecReported": s.codec_reported,
                "battery": s.battery,
                "charging": s.charging,
                "address": registry::short_address(c.address),
            })
        });
        let (model, caps) = self.capabilities();
        let preset_owner = active_id.clone().or_else(|| selection.to_setting());
        json!({
            "selection": selection.code(),
            "devices": list,
            "connected": active.is_some(),
            "audioOnly": lock(&self.inner.audio_only).clone().filter(|_| active.is_none()),
            "connecting": self.inner.connecting.load(Ordering::SeqCst),
            "status": status,
            "current": current,
            "model": model.id(),
            "modelInTable": model.in_table(),
            "capabilities": caps.iter().map(Capability::to_json).collect::<Vec<_>>(),
            "allowUnverified": config.allow_unverified,
            "batteryAlerts": { "enabled": config.battery_alerts, "thresholds": config.battery_thresholds, "hysteresis": crate::hal::alerts::HYSTERESIS },
            "presets": preset_owner.as_ref().map(|id| config.presets_json(id)).unwrap_or(Value::Array(Vec::new())),
            "presetDevice": preset_owner,
            "firmwareUpdate": { "supported": false, "reason": models::FIRMWARE_UPDATE_REASON },
        })
    }

    pub fn emit_devices(&self) {
        let event = self.devices_json();
        emit("devices", event.clone());
        lock(&self.inner.sent).1 = event;
    }

    pub fn shutdown(&self) {
        self.inner.stopped.store(true, Ordering::SeqCst);
        // Closing the queue ends the worker once it finishes what it is doing.
        lock(&self.inner.queue).take();
        if let Some(a) = lock(&self.inner.device).take() {
            a.device.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sony::backend::snapshot_of;
    use crate::sony::headphones::{NoiseMode as SonyNoise, SonyState, SonySwitch};

    /// The event built through the abstraction must equal the one the code produced
    /// before it (written out here from the old emit_state).
    #[test]
    fn headphones_event_is_unchanged() {
        let st = SonyState {
            model: None,
            firmware: Some("2.0.1".into()),
            battery: 64,
            charging: false,
            codec: 0x10,
            noise_supported: true,
            noise: SonyNoise::Ambient,
            ambient_level: 7,
            focus_on_voice: true,
            auto_ambient_supported: true,
            auto_ambient: false,
            ambient_sensitivity: 1,
            eq_supported: true,
            eq_preset: 0xA0,
            eq_bands: vec![6, 7, 8, 9, 10, 6, 6, 6, 6, 6],
            eq_centre: 6,
            speak_to_chat: Some(true),
            dsee: None,
            auto_power_off: -1,
            auto_power_off_options: vec![0x11, 0x10],
            connection_priority: 0,
            pause_when_removed: Some(false),
            volume: -1,
            switches: vec![
                SonySwitch {
                    slot: 0xD1,
                    name: Some("MULTIPOINT_SETTING".into()),
                    on: Some(true),
                },
                SonySwitch {
                    slot: 0xD2,
                    name: Some("TOUCH_PANEL_SETTING".into()),
                    on: None,
                },
            ],
            ..Default::default()
        };
        let got = headphones_json("Connected", &snapshot_of(&st), "Sony headphones");
        let expected = json!({
            "connected": true,
            "connecting": false,
            "status": "Connected",
            "model": "Sony headphones",
            "firmware": "2.0.1",
            "battery": 64,
            "charging": false,
            "codec": "LDAC",
            "noise": { "supported": true, "mode": "ambient", "ambientLevel": 7, "focusOnVoice": true, "autoAmbientSupported": true, "autoAmbient": false },
            "eq": {
                "supported": true, "preset": 0xA0, "bands": [6, 7, 8, 9, 10, 6, 6, 6, 6, 6], "centre": 6,
                "presets": [
                    { "value": 0, "name": "Off" }, { "value": 0x30, "name": "Heavy" }, { "value": 0x31, "name": "Clear" },
                    { "value": 0x32, "name": "Hard" }, { "value": 0x33, "name": "Soft" }, { "value": 0xA0, "name": "Custom" }
                ],
            },
            "speakToChat": true,
            "dsee": null,
            "pauseWhenRemoved": false,
            "priority": 0,
            "autoPowerOff": -1,
            "autoPowerOffOptions": [0x11, 0x10],
            "volume": -1,
            "switches": [{ "slot": 0xD1, "name": "Connect to 2 devices at once", "on": true }],
            "listening": null,
            "noiseButton": null,
            "voiceAssistant": null,
        });
        assert_eq!(got, expected);
        let unknown_codec = headphones_json(
            "Connected",
            &snapshot_of(&SonyState {
                codec: 0x7F,
                model: Some("WH-1000XM6".into()),
                ..Default::default()
            }),
            "Sony headphones",
        );
        assert_eq!(unknown_codec["codec"], "");
        assert_eq!(unknown_codec["model"], "WH-1000XM6");
        assert_eq!(unknown_codec["noise"]["mode"], "nc");
    }
}

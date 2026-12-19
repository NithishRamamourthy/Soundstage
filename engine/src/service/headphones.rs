//! The Headphones page's logic: finds and connects to the Sony headphones, reports their
//! settings to the app and sends changes back. All Bluetooth traffic happens on one worker
//! thread, in order; the app debounces sliders before sending.

use super::protocol::{emit, log, Args};
use crate::sony::headphones::{NoiseMode, SonyHeadphones, EQ_PRESETS};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Work = Box<dyn FnOnce(&Inner) + Send>;

struct Inner {
    device: Mutex<Option<Arc<SonyHeadphones>>>,
    connecting: AtomicBool,
    status: Mutex<String>,
    stopped: AtomicBool,
    queue: Mutex<Option<Sender<Work>>>,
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

/// The headphones report internal names such as "TOUCH_PANEL_SETTING"; make them readable.
fn friendly(raw: &str) -> String {
    match raw {
        "MULTIPOINT_SETTING" => return "Connect to 2 devices at once".into(),
        "TOUCH_PANEL_SETTING" => return "Touch sensor control panel".into(),
        "SIDETONE_SETTING" => return "Hear your own voice on calls".into(),
        _ => {}
    }
    let raw = raw.strip_suffix("_SETTING").unwrap_or(raw);
    let text = raw.replace('_', " ").trim().to_lowercase();
    let mut chars = text.chars();
    match chars.next() {
        None => raw.to_string(),
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

fn codec_name(c: i32) -> &'static str {
    match c {
        0x01 => "SBC",
        0x02 => "AAC",
        0x10 => "LDAC",
        0x20 => "aptX",
        0x21 => "aptX HD",
        0x30 => "LC3",
        _ => "",
    }
}

fn parse_mode(m: Option<String>) -> NoiseMode {
    match m.as_deref() {
        Some("ambient") => NoiseMode::Ambient,
        Some("off") => NoiseMode::Off,
        _ => NoiseMode::NoiseCancelling,
    }
}

impl Default for HeadphonesService {
    fn default() -> Self {
        Self::new()
    }
}

impl HeadphonesService {
    pub fn new() -> Self {
        HeadphonesService {
            inner: Arc::new(Inner {
                device: Mutex::new(None),
                connecting: AtomicBool::new(false),
                status: Mutex::new("Looking for headphones…".into()),
                stopped: AtomicBool::new(false),
                queue: Mutex::new(None),
            }),
        }
    }

    pub fn start(&self) {
        let mut q = self.inner.queue.lock().unwrap_or_else(|e| e.into_inner());
        if q.is_some() {
            return;
        }
        let (tx, rx) = channel::<Work>();
        *q = Some(tx);
        drop(q);
        let inner = self.inner.clone();
        let _ = std::thread::Builder::new().name("headphones".into()).spawn(move || {
            while let Ok(job) = rx.recv() {
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&inner))).is_err() {
                    log("headphones: a command failed");
                }
            }
        });
        self.try_connect();
        // Reconnect when the headphones come back, and keep the battery reading fresh.
        let me = self.clone();
        let _ = std::thread::Builder::new().name("headphones-timer".into()).spawn(move || {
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
                        me.act(|d| {
                            d.refresh_battery();
                            true
                        });
                    }
                }
            }
        });
    }

    fn queue(&self, job: impl FnOnce(&Inner) + Send + 'static) {
        if let Some(tx) = self.inner.queue.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = tx.send(Box::new(job));
        }
    }

    fn try_connect(&self) {
        if self.inner.connecting.load(Ordering::SeqCst) || self.inner.device.lock().map(|d| d.is_some()).unwrap_or(false) {
            return;
        }
        self.inner.connecting.store(true, Ordering::SeqCst);
        let me = self.clone();
        self.queue(move |inner| {
            let set_status = |s: String| *inner.status.lock().unwrap_or_else(|e| e.into_inner()) = s;
            match crate::bt::find_headphones() {
                None => set_status("Connect your Sony headphones to this PC over Bluetooth.".into()),
                Some(found) => {
                    let (m1, m2) = (me.clone(), me.clone());
                    let result = SonyHeadphones::connect(
                        found.address,
                        Box::new(move || m1.emit_state()),
                        Box::new(move || {
                            let m = m2.clone();
                            m2.queue(move |_| m.on_disconnected());
                        }),
                        Box::new(|_t| {}),
                    );
                    match result {
                        Ok(device) => {
                            *inner.device.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(device));
                            set_status("Connected".into());
                        }
                        Err(e) => set_status(format!("{}: {}", found.name, first_line(&e))),
                    }
                }
            }
            inner.connecting.store(false, Ordering::SeqCst);
            me.emit_state();
        });
    }

    fn on_disconnected(&self) {
        let old = self.inner.device.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(d) = old {
            d.close();
            *self.inner.status.lock().unwrap_or_else(|e| e.into_inner()) = "Headphones disconnected.".into();
            self.emit_state();
        }
    }

    /// Queues a command for the connected headphones; the state they report back
    /// afterwards is sent to the app.
    fn act(&self, action: impl FnOnce(&SonyHeadphones) -> bool + Send + 'static) {
        let me = self.clone();
        self.queue(move |inner| {
            let device = inner.device.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let Some(device) = device else { return };
            if !action(&device) {
                emit("error", json!({ "message": "The headphones did not accept that change." }));
            }
            me.emit_state();
        });
    }

    pub fn handle(&self, a: &Args) {
        match a.cmd().as_str() {
            "hp.connect" => self.try_connect(),
            "hp.noise" => {
                let mode = parse_mode(a.str("mode"));
                let level = a.int_or("ambientLevel", 10);
                let (voice, auto) = (a.bool_or("focusOnVoice", false), a.bool_or("autoAmbient", false));
                self.act(move |d| d.set_noise(mode, level, voice, auto));
            }
            "hp.toggleNoise" => self.act(|d| {
                let s = d.state();
                if !s.noise_supported {
                    return true;
                }
                let next = if s.noise == NoiseMode::NoiseCancelling { NoiseMode::Ambient } else { NoiseMode::NoiseCancelling };
                d.set_noise(next, s.ambient_level, s.focus_on_voice, s.auto_ambient)
            }),
            "hp.setNoiseMode" => {
                let mode = parse_mode(a.str("mode"));
                self.act(move |d| {
                    let s = d.state();
                    !s.noise_supported || d.set_noise(mode, s.ambient_level, s.focus_on_voice, s.auto_ambient)
                });
            }
            "hp.eqPreset" => {
                let v = a.int_or("value", 0);
                self.act(move |d| d.set_eq_preset(v));
            }
            "hp.eqBands" => {
                let steps = a.ints("steps");
                if !steps.is_empty() {
                    self.act(move |d| d.set_eq_bands(&steps));
                }
            }
            "hp.speakToChat" => {
                let on = a.bool_or("on", false);
                self.act(move |d| d.set_speak_to_chat(on));
            }
            "hp.dsee" => {
                let on = a.bool_or("on", false);
                self.act(move |d| d.set_dsee(on));
            }
            "hp.pauseWhenRemoved" => {
                let on = a.bool_or("on", false);
                self.act(move |d| d.set_pause_when_removed(on));
            }
            "hp.priority" => {
                let v = a.int_or("value", 0);
                self.act(move |d| d.set_connection_priority(v));
            }
            "hp.autoPowerOff" => {
                let v = a.int_or("value", 0);
                self.act(move |d| d.set_auto_power_off(v));
            }
            "hp.volume" => {
                let v = a.int_or("value", 0);
                self.act(move |d| d.set_volume(v));
            }
            "hp.switch" => {
                let slot = a.int_or("slot", 0);
                let on = a.bool_or("on", false);
                if (0xD1..=0xD4).contains(&slot) {
                    self.act(move |d| d.set_switch(slot as u8, on));
                }
            }
            // The app asks the user to confirm before it sends this.
            "hp.powerOff" => self.act(|d| d.power_off()),
            other => log(&format!("unknown command: {}", other)),
        }
    }

    pub fn emit_state(&self) {
        let device = self.inner.device.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let status = self.inner.status.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(device) = device else {
            emit("headphones", json!({ "connected": false, "connecting": self.inner.connecting.load(Ordering::SeqCst), "status": status }));
            return;
        };
        let s = device.state();
        emit(
            "headphones",
            json!({
                "connected": true,
                "connecting": false,
                "status": status,
                "model": s.model.clone().unwrap_or_else(|| "Sony headphones".into()),
                "firmware": s.firmware,
                "battery": s.battery,
                "charging": s.charging,
                "codec": codec_name(s.codec),
                "noise": {
                    "supported": s.noise_supported,
                    "mode": match s.noise { NoiseMode::Ambient => "ambient", NoiseMode::Off => "off", NoiseMode::NoiseCancelling => "nc" },
                    "ambientLevel": s.ambient_level,
                    "focusOnVoice": s.focus_on_voice,
                    "autoAmbientSupported": s.auto_ambient_supported,
                    "autoAmbient": s.auto_ambient,
                },
                "eq": {
                    "supported": s.eq_supported,
                    "preset": s.eq_preset,
                    "bands": s.eq_bands,
                    "centre": s.eq_centre,
                    "presets": EQ_PRESETS.iter().map(|(v, n)| json!({ "value": v, "name": n })).collect::<Vec<_>>(),
                },
                "speakToChat": s.speak_to_chat,
                "dsee": s.dsee,
                "pauseWhenRemoved": s.pause_when_removed,
                "priority": s.connection_priority,
                "autoPowerOff": s.auto_power_off,
                "autoPowerOffOptions": s.auto_power_off_options,
                "volume": s.volume,
                "switches": s.switches.iter().filter_map(|w| match (&w.name, w.on) {
                    (Some(n), Some(on)) => Some(json!({ "slot": w.slot as i32, "name": friendly(n), "on": on })),
                    _ => None,
                }).collect::<Vec<_>>(),
            }),
        );
    }

    pub fn shutdown(&self) {
        self.inner.stopped.store(true, Ordering::SeqCst);
        // Closing the queue ends the worker once it finishes what it is doing.
        self.inner.queue.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(d) = self.inner.device.lock().unwrap_or_else(|e| e.into_inner()).take() {
            d.close();
        }
    }
}

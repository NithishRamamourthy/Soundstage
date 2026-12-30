//! Headphone hardware abstraction: what any headphone control backend offers, independent
//! of the vendor protocol behind it. docs/hardware-abstraction.md describes the design.
//!
//! - `HeadphoneDevice` is one connected headset's control channel (Sony's is in
//!   sony/backend.rs). The service talks only to this trait.
//! - `DeviceSnapshot` is everything the headset reported, in vendor-neutral terms. A value
//!   the headset never reported stays `None` (or `supported: false`); nothing is assumed.
//! - `models` says, per model, which features are implemented and verified for it;
//!   `capabilities` combines that table with what the connected headset actually reported.
//! - `registry` lists candidate devices (paired Bluetooth headsets) and picks one;
//!   `alerts` raises low-battery alerts once per crossing; `presets` keeps the persisted
//!   per-device settings (`Devices` in settings.json).
//!
//! Firmware updates are not part of the abstraction: no documented, safe update protocol
//! is known for these headsets, so none is implemented (see the docs).

pub mod alerts;
pub mod capabilities;
pub mod models;
pub mod presets;
pub mod registry;

use std::sync::Arc;

/// Noise control mode, as every backend understands it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NoiseMode {
    Off,
    #[default]
    NoiseCancelling,
    Ambient,
}

impl NoiseMode {
    /// The protocol names the app uses ("nc", "ambient", "off").
    pub fn code(self) -> &'static str {
        match self {
            NoiseMode::Off => "off",
            NoiseMode::NoiseCancelling => "nc",
            NoiseMode::Ambient => "ambient",
        }
    }
    pub fn from_code(code: Option<&str>) -> NoiseMode {
        match code {
            Some("ambient") => NoiseMode::Ambient,
            Some("off") => NoiseMode::Off,
            _ => NoiseMode::NoiseCancelling,
        }
    }
}

/// The headset's own listening mode (its processing, not Soundstage's).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ListeningMode {
    #[default]
    Standard,
    BackgroundMusic,
    Cinema,
}

impl ListeningMode {
    pub fn code(self) -> &'static str {
        match self {
            ListeningMode::Standard => "standard",
            ListeningMode::BackgroundMusic => "backgroundMusic",
            ListeningMode::Cinema => "cinema",
        }
    }
    pub fn from_code(code: Option<&str>) -> Option<ListeningMode> {
        Some(match code? {
            "standard" => ListeningMode::Standard,
            "backgroundMusic" => ListeningMode::BackgroundMusic,
            "cinema" => ListeningMode::Cinema,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListeningState {
    pub mode: ListeningMode,
    /// How far away background music sounds: 0 small, 1 medium, 2 large room.
    pub room_size: i32,
    /// Whether the headset says the mode can be switched on now; None: it has no such mode.
    pub background_music: Option<bool>,
    pub cinema: Option<bool>,
}

/// The voice assistant the headset's button or voice control starts.
#[derive(Clone, Debug, PartialEq)]
pub struct AssistantState {
    /// Backend-specific code of the current choice.
    pub value: i32,
    /// The choices the headset offers, with their names.
    pub options: Vec<(i32, String)>,
    /// False while the headset does not let it be changed.
    pub available: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NoiseState {
    /// The headset answered a noise control query in a layout the backend understands.
    pub supported: bool,
    pub mode: NoiseMode,
    /// 1..20; meaningful only when `supported`.
    pub ambient_level: i32,
    pub focus_on_voice: bool,
    pub auto_ambient_supported: bool,
    pub auto_ambient: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EqPreset {
    pub value: i32,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EqState {
    pub supported: bool,
    pub preset: i32,
    /// Raw band steps as the headset reports them; `centre` is flat.
    pub bands: Vec<i32>,
    pub centre: i32,
    /// The presets this backend can select.
    pub presets: Vec<EqPreset>,
}

/// One of the headset's own named switches (Sony reports a few, such as multipoint and the
/// touch panel, by name).
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceSwitch {
    pub slot: u8,
    /// The name exactly as the headset reported it.
    pub raw_name: Option<String>,
    /// A readable form of it.
    pub name: Option<String>,
    pub on: Option<bool>,
}

/// Everything a connected headset has reported. `None` means "not reported".
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceSnapshot {
    pub model: Option<String>,
    pub firmware: Option<String>,
    /// Percent.
    pub battery: Option<i32>,
    pub charging: bool,
    /// Whether the headset reported its codec at all.
    pub codec_reported: bool,
    /// The codec's name, when the backend knows the code.
    pub codec: Option<String>,
    pub noise: NoiseState,
    pub eq: EqState,
    pub speak_to_chat: Option<bool>,
    pub dsee: Option<bool>,
    pub pause_when_removed: Option<bool>,
    /// Backend-specific code of the current choice.
    pub auto_power_off: Option<i32>,
    pub auto_power_off_options: Vec<i32>,
    pub connection_priority: Option<i32>,
    pub volume: Option<i32>,
    pub switches: Vec<DeviceSwitch>,
    pub listening: Option<ListeningState>,
    /// What the noise control button steps through: 1 NC, ambient, off; 2 NC, ambient;
    /// 3 NC, off; 4 ambient, off.
    pub noise_button: Option<i32>,
    pub voice_assistant: Option<AssistantState>,
}

impl DeviceSnapshot {
    /// The switch with this raw name, if the headset reported one.
    pub fn switch_named(&self, raw: &str) -> Option<&DeviceSwitch> {
        self.switches
            .iter()
            .find(|s| s.raw_name.as_deref() == Some(raw))
    }
}

/// One connected headset's control channel. Every setter returns whether the headset
/// accepted the change (false also when the feature was never reported). Implementations
/// do blocking I/O, so callers run them off the command thread.
pub trait HeadphoneDevice: Send + Sync {
    /// "sony", for example.
    fn vendor(&self) -> &'static str;
    /// What to call the headset when it has not reported its model.
    fn fallback_name(&self) -> &'static str;
    fn snapshot(&self) -> DeviceSnapshot;
    fn refresh_battery(&self);
    fn set_noise(
        &self,
        mode: NoiseMode,
        ambient_level: i32,
        focus_on_voice: bool,
        auto_ambient: bool,
    ) -> bool;
    fn set_eq_preset(&self, preset: i32) -> bool;
    fn set_eq_bands(&self, steps: &[i32]) -> bool;
    fn set_speak_to_chat(&self, on: bool) -> bool;
    fn set_dsee(&self, on: bool) -> bool;
    fn set_pause_when_removed(&self, on: bool) -> bool;
    fn set_switch(&self, slot: u8, on: bool) -> bool;
    fn set_auto_power_off(&self, code: i32) -> bool;
    fn set_connection_priority(&self, priority: i32) -> bool;
    fn set_volume(&self, volume: i32) -> bool;
    fn set_listening_mode(&self, mode: ListeningMode, room_size: Option<i32>) -> bool;
    fn set_noise_button(&self, code: i32) -> bool;
    fn set_voice_assistant(&self, code: i32) -> bool;
    fn power_off(&self) -> bool;
    fn close(&self);
}

/// Callbacks a backend calls from its reader thread.
pub struct DeviceCallbacks {
    /// The headset reported a changed value.
    pub changed: Box<dyn Fn() + Send + Sync>,
    /// The control channel closed.
    pub disconnected: Box<dyn Fn() + Send + Sync>,
    /// Raw traffic, for debugging.
    pub trace: Box<dyn Fn(String) + Send + Sync>,
}

/// Opens the control channel of a discovered device with the backend for its vendor.
pub fn connect(
    candidate: &registry::Candidate,
    callbacks: DeviceCallbacks,
) -> Result<Arc<dyn HeadphoneDevice>, String> {
    match candidate.vendor {
        registry::Vendor::Sony => crate::sony::backend::connect(candidate.address, callbacks),
    }
}

//! Persisted device settings: `Devices` in settings.json. Holds which headset to control,
//! the battery alert settings, whether unverified controls are allowed, and per-device
//! presets (snapshots of the headset's own settings), keyed by the hashed device id from
//! registry.rs, never by Bluetooth address.

use super::capabilities::Capability;
use super::models::Feature;
use super::{DeviceSnapshot, NoiseMode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub const MAX_PRESETS_PER_DEVICE: usize = 20;
pub const MAX_KNOWN_DEVICES: usize = 16;
pub const MAX_NAME_CHARS: usize = 48;

/// The headset's own settings captured in a preset. A value the headset did not report
/// (or whose feature was not enabled) is None and is left alone when applying.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct PresetValues {
    /// "nc", "ambient" or "off".
    pub noise_mode: Option<String>,
    pub ambient_level: Option<i32>,
    pub focus_on_voice: Option<bool>,
    pub auto_ambient: Option<bool>,
    pub eq_preset: Option<i32>,
    /// Raw custom band steps (applied only when the preset is the custom one).
    pub eq_bands: Vec<i32>,
    pub dsee: Option<bool>,
    pub speak_to_chat: Option<bool>,
    pub pause_when_removed: Option<bool>,
    pub auto_power_off: Option<i32>,
    pub connection_priority: Option<i32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct DevicePreset {
    pub name: String,
    /// Unix seconds.
    pub saved_at: u64,
    /// The model the preset was saved on.
    pub model: String,
    pub values: PresetValues,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct KnownDevice {
    /// The Bluetooth name when last seen.
    pub name: String,
    pub model: String,
    /// Unix seconds.
    pub last_seen: u64,
    pub presets: Vec<DevicePreset>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct DevicesConfig {
    /// The device id to control, or None for automatic (first connected).
    pub selected: Option<String>,
    pub battery_alerts: bool,
    /// Percent levels that alert, highest first.
    pub battery_thresholds: Vec<i32>,
    /// Send controls that are not verified on the connected model.
    pub allow_unverified: bool,
    /// Per-device records, keyed by hashed device id.
    pub known: BTreeMap<String, KnownDevice>,
}

impl Default for DevicesConfig {
    fn default() -> Self {
        DevicesConfig {
            selected: None,
            battery_alerts: true,
            battery_thresholds: vec![20, 10],
            allow_unverified: false,
            known: BTreeMap::new(),
        }
    }
}

/// Checks a preset name: 1..=48 characters after trimming, no control characters.
pub fn clean_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("A preset needs a name.".into());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(format!(
            "Preset names can be at most {} characters.",
            MAX_NAME_CHARS
        ));
    }
    if name.chars().any(char::is_control) {
        return Err("Preset names cannot contain control characters.".into());
    }
    Ok(name.to_string())
}

fn enabled(caps: &[Capability], f: Feature) -> bool {
    caps.iter().any(|c| c.feature == f && c.enabled)
}

/// The current headset settings worth keeping, limited to enabled features.
pub fn capture(s: &DeviceSnapshot, caps: &[Capability]) -> PresetValues {
    let on = |f| enabled(caps, f);
    let noise = on(Feature::NoiseControl) && s.noise.supported;
    PresetValues {
        noise_mode: noise.then(|| s.noise.mode.code().to_string()),
        ambient_level: (noise && on(Feature::AmbientLevel)).then_some(s.noise.ambient_level),
        focus_on_voice: (noise && on(Feature::FocusOnVoice)).then_some(s.noise.focus_on_voice),
        auto_ambient: (noise && on(Feature::AutoAmbient) && s.noise.auto_ambient_supported)
            .then_some(s.noise.auto_ambient),
        eq_preset: (on(Feature::EqPresets) && s.eq.supported).then_some(s.eq.preset),
        eq_bands: if on(Feature::Equalizer) && s.eq.supported {
            s.eq.bands.clone()
        } else {
            Vec::new()
        },
        dsee: s.dsee.filter(|_| on(Feature::Dsee)),
        speak_to_chat: s.speak_to_chat.filter(|_| on(Feature::SpeakToChat)),
        pause_when_removed: s
            .pause_when_removed
            .filter(|_| on(Feature::PauseWhenRemoved)),
        auto_power_off: s.auto_power_off.filter(|_| on(Feature::AutoPowerOff)),
        connection_priority: s
            .connection_priority
            .filter(|_| on(Feature::ConnectionPriority)),
    }
}

/// One command to send when applying a preset.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Noise {
        mode: NoiseMode,
        ambient_level: i32,
        focus_on_voice: bool,
        auto_ambient: bool,
    },
    EqPreset(i32),
    EqBands(Vec<i32>),
    Dsee(bool),
    SpeakToChat(bool),
    PauseWhenRemoved(bool),
    AutoPowerOff(i32),
    ConnectionPriority(i32),
}

/// What applying a preset to the connected headset will send, and what it skips (feature
/// not enabled on this headset now) with the reason. `current` fills noise values the
/// preset does not carry, since noise control is one message.
pub fn plan(
    values: &PresetValues,
    caps: &[Capability],
    current: &DeviceSnapshot,
) -> (Vec<Step>, Vec<String>) {
    let mut steps = Vec::new();
    let mut skipped = Vec::new();
    fn want(caps: &[Capability], skipped: &mut Vec<String>, f: Feature, present: bool) -> bool {
        if !present {
            return false;
        }
        if enabled(caps, f) {
            return true;
        }
        skipped.push(format!(
            "{}: not available on these headphones now",
            f.label()
        ));
        false
    }
    if want(
        caps,
        &mut skipped,
        Feature::NoiseControl,
        values.noise_mode.is_some(),
    ) {
        steps.push(Step::Noise {
            mode: NoiseMode::from_code(values.noise_mode.as_deref()),
            ambient_level: values
                .ambient_level
                .unwrap_or(current.noise.ambient_level)
                .clamp(1, 20),
            focus_on_voice: values
                .focus_on_voice
                .unwrap_or(current.noise.focus_on_voice),
            auto_ambient: values.auto_ambient.unwrap_or(current.noise.auto_ambient),
        });
    }
    let custom = values
        .eq_preset
        .map(|p| {
            current
                .eq
                .presets
                .iter()
                .any(|x| x.value == p && x.name == "Custom")
        })
        .unwrap_or(false);
    if want(
        caps,
        &mut skipped,
        Feature::EqPresets,
        values.eq_preset.is_some(),
    ) {
        if custom && !values.eq_bands.is_empty() && enabled(caps, Feature::Equalizer) {
            // Setting the bands selects the custom preset with them in one message.
            steps.push(Step::EqBands(values.eq_bands.clone()));
        } else if let Some(p) = values.eq_preset {
            steps.push(Step::EqPreset(p));
        }
    }
    if let Some(v) = values
        .dsee
        .filter(|_| want(caps, &mut skipped, Feature::Dsee, true))
    {
        steps.push(Step::Dsee(v));
    }
    if let Some(v) = values
        .speak_to_chat
        .filter(|_| want(caps, &mut skipped, Feature::SpeakToChat, true))
    {
        steps.push(Step::SpeakToChat(v));
    }
    if let Some(v) = values
        .pause_when_removed
        .filter(|_| want(caps, &mut skipped, Feature::PauseWhenRemoved, true))
    {
        steps.push(Step::PauseWhenRemoved(v));
    }
    if let Some(v) = values
        .auto_power_off
        .filter(|_| want(caps, &mut skipped, Feature::AutoPowerOff, true))
    {
        // Only codes this headset offers.
        if current.auto_power_off_options.is_empty() || current.auto_power_off_options.contains(&v)
        {
            steps.push(Step::AutoPowerOff(v));
        } else {
            skipped.push(format!(
                "{}: this headset does not offer that choice",
                Feature::AutoPowerOff.label()
            ));
        }
    }
    if let Some(v) = values
        .connection_priority
        .filter(|_| want(caps, &mut skipped, Feature::ConnectionPriority, true))
    {
        steps.push(Step::ConnectionPriority(v));
    }
    (steps, skipped)
}

impl DevicesConfig {
    /// Values that came from a hand-edited file, brought into range.
    pub fn sanitize(&mut self) {
        self.battery_thresholds = super::alerts::normalize_thresholds(&self.battery_thresholds);
        for d in self.known.values_mut() {
            d.presets.retain(|p| clean_name(&p.name).is_ok());
            d.presets.truncate(MAX_PRESETS_PER_DEVICE);
        }
        self.trim_known();
    }

    /// Notes that a device was seen (keeps its name and model current).
    pub fn touch(&mut self, id: &str, name: &str, model: &str, now: u64) {
        let d = self.known.entry(id.to_string()).or_default();
        d.name = name.to_string();
        if !model.is_empty() {
            d.model = model.to_string();
        }
        d.last_seen = now;
        self.trim_known();
    }

    /// Keeps at most MAX_KNOWN_DEVICES records, dropping the longest unseen first, and
    /// devices with presets only after all devices without.
    fn trim_known(&mut self) {
        while self.known.len() > MAX_KNOWN_DEVICES {
            let victim = self
                .known
                .iter()
                .filter(|(id, _)| Some(id.as_str()) != self.selected.as_deref())
                .min_by_key(|(_, d)| (!d.presets.is_empty(), d.last_seen))
                .map(|(id, _)| id.clone());
            match victim {
                Some(id) => {
                    self.known.remove(&id);
                }
                None => break,
            }
        }
    }

    pub fn presets(&self, id: &str) -> &[DevicePreset] {
        self.known
            .get(id)
            .map(|d| d.presets.as_slice())
            .unwrap_or(&[])
    }

    /// Saves (or replaces, by case-insensitive name) a preset for a device. Returns the
    /// stored name and whether it was new.
    pub fn save_preset(
        &mut self,
        id: &str,
        name: &str,
        model: &str,
        values: PresetValues,
        now: u64,
    ) -> Result<(String, bool), String> {
        let name = clean_name(name)?;
        let d = self.known.entry(id.to_string()).or_default();
        if let Some(p) = d
            .presets
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(&name))
        {
            *p = DevicePreset {
                name: name.clone(),
                saved_at: now,
                model: model.to_string(),
                values,
            };
            return Ok((name, false));
        }
        if d.presets.len() >= MAX_PRESETS_PER_DEVICE {
            return Err(format!(
                "A device can keep at most {} presets; delete one first.",
                MAX_PRESETS_PER_DEVICE
            ));
        }
        d.presets.push(DevicePreset {
            name: name.clone(),
            saved_at: now,
            model: model.to_string(),
            values,
        });
        Ok((name, true))
    }

    pub fn find_preset(&self, id: &str, name: &str) -> Option<&DevicePreset> {
        self.presets(id)
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name.trim()))
    }

    pub fn delete_preset(&mut self, id: &str, name: &str) -> Result<String, String> {
        let d = self
            .known
            .get_mut(id)
            .ok_or_else(|| "These headphones have no presets.".to_string())?;
        let i = d
            .presets
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(name.trim()))
            .ok_or_else(|| format!("No preset named \"{}\".", name.trim()))?;
        Ok(d.presets.remove(i).name)
    }

    pub fn presets_json(&self, id: &str) -> Value {
        Value::Array(
            self.presets(id)
                .iter()
                .map(|p| json!({ "name": p.name, "savedAt": p.saved_at, "model": p.model, "values": serde_json::to_value(&p.values).unwrap_or(Value::Null) }))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hal::capabilities::resolve;
    use crate::hal::models::Model;
    use crate::hal::{EqPreset, EqState, NoiseState};

    fn snapshot() -> DeviceSnapshot {
        DeviceSnapshot {
            battery: Some(50),
            noise: NoiseState {
                supported: true,
                mode: NoiseMode::Ambient,
                ambient_level: 12,
                focus_on_voice: true,
                auto_ambient_supported: false,
                auto_ambient: false,
            },
            eq: EqState {
                supported: true,
                preset: 0xA0,
                bands: vec![6, 7, 8, 6, 6, 6, 6, 6, 6, 6],
                centre: 6,
                presets: vec![
                    EqPreset {
                        value: 0,
                        name: "Off".into(),
                    },
                    EqPreset {
                        value: 0xA0,
                        name: "Custom".into(),
                    },
                ],
            },
            dsee: Some(true),
            speak_to_chat: None,
            auto_power_off: Some(0x11),
            auto_power_off_options: vec![0x11, 0x10],
            ..Default::default()
        }
    }

    #[test]
    fn capture_keeps_only_enabled_reported_values() {
        let s = snapshot();
        let caps = resolve(&Model::Wh1000Xm6, Some(&s), None, false);
        let v = capture(&s, &caps);
        assert_eq!(v.noise_mode.as_deref(), Some("ambient"));
        assert_eq!(v.ambient_level, Some(12));
        assert_eq!(v.focus_on_voice, Some(true));
        assert_eq!(v.auto_ambient, None);
        assert_eq!(v.eq_preset, Some(0xA0));
        assert_eq!(v.eq_bands.len(), 10);
        assert_eq!(v.dsee, Some(true));
        assert_eq!(v.speak_to_chat, None);
        assert_eq!(v.auto_power_off, Some(0x11));
        // An unverified model captures nothing it may not send.
        let caps5 = resolve(&Model::Wh1000Xm5, Some(&s), None, false);
        assert_eq!(capture(&s, &caps5), PresetValues::default());
    }

    #[test]
    fn plan_sends_enabled_values_and_reports_skips() {
        let s = snapshot();
        let caps = resolve(&Model::Wh1000Xm6, Some(&s), None, false);
        let values = PresetValues {
            speak_to_chat: Some(true),
            auto_power_off: Some(0x02),
            ..capture(&s, &caps)
        };
        let (steps, skipped) = plan(&values, &caps, &s);
        assert_eq!(
            steps[0],
            Step::Noise {
                mode: NoiseMode::Ambient,
                ambient_level: 12,
                focus_on_voice: true,
                auto_ambient: false
            }
        );
        assert!(steps.contains(&Step::EqBands(vec![6, 7, 8, 6, 6, 6, 6, 6, 6, 6])));
        assert!(!steps.iter().any(|s| matches!(s, Step::EqPreset(_))));
        assert!(steps.contains(&Step::Dsee(true)));
        assert!(!steps.iter().any(|s| matches!(s, Step::SpeakToChat(_))));
        assert_eq!(skipped.len(), 2, "{:?}", skipped);
        // A plain preset is selected by value.
        let (steps, _) = plan(
            &PresetValues {
                eq_preset: Some(0),
                ..Default::default()
            },
            &caps,
            &s,
        );
        assert_eq!(steps, vec![Step::EqPreset(0)]);
        // Unverified model: nothing is sent.
        let caps5 = resolve(&Model::Wh1000Xm5, Some(&s), None, false);
        let (steps, skipped) = plan(&values, &caps5, &s);
        assert!(steps.is_empty());
        assert!(!skipped.is_empty());
    }

    #[test]
    fn presets_are_stored_per_device_and_bounded() {
        let mut c = DevicesConfig::default();
        let (n, new) = c
            .save_preset(
                "dev1",
                " Commute ",
                "WH-1000XM6",
                PresetValues::default(),
                10,
            )
            .unwrap();
        assert_eq!((n.as_str(), new), ("Commute", true));
        let (_, new) = c
            .save_preset(
                "dev1",
                "commute",
                "WH-1000XM6",
                PresetValues {
                    dsee: Some(true),
                    ..Default::default()
                },
                11,
            )
            .unwrap();
        assert!(!new);
        assert_eq!(c.presets("dev1").len(), 1);
        assert_eq!(
            c.find_preset("dev1", "COMMUTE").unwrap().values.dsee,
            Some(true)
        );
        assert!(c.presets("dev2").is_empty());
        assert!(c
            .save_preset("dev1", "", "", PresetValues::default(), 0)
            .is_err());
        assert!(c
            .save_preset("dev1", &"x".repeat(49), "", PresetValues::default(), 0)
            .is_err());
        for i in 1..MAX_PRESETS_PER_DEVICE {
            c.save_preset("dev1", &format!("p{}", i), "", PresetValues::default(), 0)
                .unwrap();
        }
        assert!(c
            .save_preset("dev1", "one too many", "", PresetValues::default(), 0)
            .is_err());
        // Replacing keeps the newer spelling of the name.
        assert_eq!(c.delete_preset("dev1", "COMMUTE").unwrap(), "commute");
        assert!(c.delete_preset("dev1", "commute").is_err());
        assert!(c.delete_preset("nope", "x").is_err());
    }

    #[test]
    fn known_devices_are_bounded_keeping_ones_with_presets() {
        let mut c = DevicesConfig::default();
        c.save_preset("keep", "A", "", PresetValues::default(), 0)
            .unwrap();
        for i in 0..MAX_KNOWN_DEVICES + 5 {
            c.touch(
                &format!("d{}", i),
                "WH-1000XM6",
                "WH-1000XM6",
                100 + i as u64,
            );
        }
        assert_eq!(c.known.len(), MAX_KNOWN_DEVICES);
        assert!(c.known.contains_key("keep"));
        assert!(!c.known.contains_key("d0"));
    }

    #[test]
    fn settings_round_trip_in_pascal_case_with_defaults() {
        let mut c = DevicesConfig::default();
        c.save_preset(
            "abc",
            "Office",
            "WH-1000XM6",
            PresetValues {
                noise_mode: Some("nc".into()),
                ..Default::default()
            },
            5,
        )
        .unwrap();
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!(v["BatteryThresholds"], json!([20, 10]));
        assert_eq!(v["Known"]["abc"]["Presets"][0]["Values"]["NoiseMode"], "nc");
        let back: DevicesConfig = serde_json::from_value(v).unwrap();
        assert_eq!(back, c);
        let partial: DevicesConfig = serde_json::from_value(
            json!({ "AllowUnverified": true, "BatteryThresholds": [5, 300, 50] }),
        )
        .unwrap();
        assert!(partial.battery_alerts);
        assert!(partial.allow_unverified);
        let mut p = partial.clone();
        p.sanitize();
        assert_eq!(p.battery_thresholds, vec![50, 5]);
    }
}

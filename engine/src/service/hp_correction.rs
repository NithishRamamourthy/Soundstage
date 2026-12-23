//! Headphone correction settings and decisions: which model's correction applies, the
//! "HeadphoneCorrection" key in settings.json, and the notes the Calibration page shows.
//! The stage itself and the file formats are in dsp/fx/correction.rs; the commands are in
//! app/correction_cmds.rs. Nothing here runs on the audio thread.
//!
//! Which model is in use:
//! - "auto" (the default): the model the HAL identifies (`hal::models::detect`) in the
//!   name of the Windows output device Soundstage plays to, because that is where the
//!   sound goes; otherwise the model of the headphones whose control channel is connected
//!   (`hal::models::identify`: what they report, else their Bluetooth name). Only the
//!   models in the HAL's table (WH-1000XM6, WH-1000XM5, WH-1000XM4) count.
//! - a model chosen by hand: always that model, whatever is connected.
//! - "none": no correction.
//!
//! A model's correction applies when it exists and is switched on. Measurement data is
//! only what the user imported; none is built in (see dsp/fx/correction.rs).

use crate::dsp::fx::correction::{self, clean_label, Correction, MeasuredMode};
use crate::hal::models::{self, Model};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// The format of the "HeadphoneCorrection" object this engine writes.
pub const CONFIG_VERSION: u32 = 1;
/// Most models kept (the three table models, and room for models a newer version adds).
pub const MAX_MODELS: usize = 16;
pub const AUTO: &str = "auto";
pub const NONE: &str = "none";

/// settings.json "HeadphoneCorrection".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct HeadphoneCorrectionConfig {
    /// Format of this object (`CONFIG_VERSION`); a newer number is kept, never lowered.
    pub version: u32,
    /// "auto" follows the headphones in use, "none" turns correction off, or a model id
    /// ("WH-1000XM5") chosen by hand.
    pub model: String,
    /// Each model's imported correction, by model id.
    pub models: BTreeMap<String, Correction>,
    /// Fields a newer Soundstage added, kept so saving never drops them.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for HeadphoneCorrectionConfig {
    fn default() -> Self {
        HeadphoneCorrectionConfig {
            version: CONFIG_VERSION,
            model: AUTO.into(),
            models: BTreeMap::new(),
            extra: Map::new(),
        }
    }
}

/// The table model a name refers to ("wh1000xm5" gives "WH-1000XM5"), if any.
pub fn table_model(name: &str) -> Option<String> {
    let m = models::detect(name);
    m.in_table().then(|| m.id().to_string())
}

/// Checks a model choice from a command: "auto", "none" or a table model.
pub fn check_choice(choice: &str) -> Result<String, String> {
    let c = choice.trim();
    if c.eq_ignore_ascii_case(AUTO) {
        return Ok(AUTO.into());
    }
    if c.eq_ignore_ascii_case(NONE) {
        return Ok(NONE.into());
    }
    match table_model(c) {
        // a model id, not a sentence that happens to contain one
        Some(id) if c.chars().count() <= 16 => Ok(id),
        _ => Err(format!(
            "\"{}\" is not a model Soundstage can correct; choose auto, none, {}",
            short(c),
            correction::MODELS
                .iter()
                .map(|m| m.id)
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn short(s: &str) -> String {
    s.chars().take(40).collect()
}

impl HeadphoneCorrectionConfig {
    /// Drops what is not valid (a correction that fails the file checks, a model name
    /// that is not one, more than `MAX_MODELS`) and repairs a bad choice to "auto". Used
    /// on load, where a hand-edited file must never stop the engine or put an
    /// out-of-range filter in the audio path. A model name this version does not know is
    /// kept (a newer Soundstage may have written it) but never applied. Returns true if
    /// anything changed.
    pub fn sanitize(&mut self) -> bool {
        let before = self.clone();
        if self.version == 0 {
            self.version = CONFIG_VERSION;
        }
        self.model = check_choice(&self.model).unwrap_or_else(|_| AUTO.into());
        let mut kept: BTreeMap<String, Correction> = BTreeMap::new();
        for (key, c) in std::mem::take(&mut self.models) {
            if c.validate().is_err() {
                continue;
            }
            let id = match table_model(&key) {
                Some(id) => id,
                None => match clean_label(&key, false) {
                    Ok(k) => k,
                    Err(_) => continue,
                },
            };
            if kept.len() >= MAX_MODELS || kept.contains_key(&id) {
                continue;
            }
            kept.insert(id, c);
        }
        self.models = kept;
        *self != before
    }

    /// Whether the user chose a model by hand (or none).
    pub fn manual(&self) -> bool {
        self.model != AUTO
    }

    /// The model whose correction is in use: the hand choice, or with "auto" the
    /// detected one; None for "none" or when nothing is detected.
    pub fn effective(&self, detected: Option<&str>) -> Option<String> {
        match self.model.as_str() {
            AUTO => detected.map(str::to_string),
            NONE => None,
            m => Some(m.to_string()),
        }
    }

    /// The correction to apply for the model in use, if it has one and it is on.
    pub fn applied(&self, detected: Option<&str>) -> Option<&Correction> {
        let id = self.effective(detected)?;
        self.models.get(&id).filter(|c| c.enabled)
    }
}

/// Where the model in use was recognised.
#[derive(Clone, Debug, PartialEq)]
pub struct Detection {
    pub model: String,
    /// "output" (the Windows output device's name) or "headphones" (the connected control
    /// channel).
    pub from: &'static str,
    /// The name it was recognised in.
    pub name: String,
}

/// The table model in use: from the Windows output device's name first (where the sound
/// goes), else from the connected headphones' identification.
pub fn detect(output_name: Option<&str>, headset: Option<(&Model, &str)>) -> Option<Detection> {
    if let Some(name) = output_name {
        let m = models::detect(name);
        if m.in_table() {
            return Some(Detection {
                model: m.id().to_string(),
                from: "output",
                name: name.to_string(),
            });
        }
    }
    let (m, name) = headset?;
    m.in_table().then(|| Detection {
        model: m.id().to_string(),
        from: "headphones",
        name: name.to_string(),
    })
}

/// What the connected headphones report about their own sound, as far as this model's
/// capability table lets it be read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeadsetSound {
    /// The connected headset's model id.
    pub model: Option<String>,
    /// "nc", "ambient" or "off" when the noise control mode can be read on this model.
    pub noise: Option<&'static str>,
    /// Why the noise control mode cannot be read, when it cannot.
    pub noise_unreadable: Option<String>,
    /// Whether the headphones' own EQ is flat (preset "Off" or every band centred), when
    /// it can be read.
    pub eq_flat: Option<bool>,
    /// The headphones' own EQ preset name, when it can be read.
    pub eq_preset: Option<String>,
}

impl HeadsetSound {
    fn to_json(&self) -> Value {
        json!({ "model": self.model, "noiseMode": self.noise, "noiseUnreadable": self.noise_unreadable, "eqFlat": self.eq_flat, "eqPreset": self.eq_preset })
    }
}

/// Builds the headset view from a snapshot, reading the noise mode and EQ only where the
/// capability table enables them on this model (supported, or not verified and the user
/// allowed unverified controls) and the headset answered.
pub fn headset_sound(
    model: &Model,
    s: &crate::hal::DeviceSnapshot,
    allow_unverified: bool,
) -> HeadsetSound {
    use crate::hal::capabilities::gate;
    use crate::hal::models::Feature;
    let mut out = HeadsetSound {
        model: Some(model.id().to_string()),
        ..Default::default()
    };
    match gate(model, Feature::NoiseControl, allow_unverified) {
        Ok(()) if s.noise.supported => out.noise = Some(s.noise.mode.code()),
        Ok(()) => {
            out.noise_unreadable =
                Some("The headphones did not report their noise control mode.".into())
        }
        Err(why) => out.noise_unreadable = Some(why),
    }
    if gate(model, Feature::Equalizer, allow_unverified).is_ok() && s.eq.supported {
        let name =
            s.eq.presets
                .iter()
                .find(|p| p.value == s.eq.preset)
                .map(|p| p.name.clone());
        let off = name
            .as_deref()
            .map(|n| n.eq_ignore_ascii_case("Off"))
            .unwrap_or(false);
        let centred = !s.eq.bands.is_empty() && s.eq.bands.iter().all(|b| *b == s.eq.centre);
        out.eq_flat = Some(off || centred);
        out.eq_preset = name;
    }
    out
}

fn noise_label(code: &str) -> &'static str {
    match code {
        "nc" => "noise cancelling on",
        "ambient" => "ambient sound on",
        _ => "noise cancelling off",
    }
}

/// The notes the Calibration page shows next to the correction in use. They say what
/// cannot be checked or does not match, never that a mode is compensated without data.
pub fn notes(
    applied: Option<&Correction>,
    effective: Option<&str>,
    headset: &HeadsetSound,
    processing_on: bool,
) -> Vec<String> {
    let mut out = Vec::new();
    let Some(c) = applied else { return out };
    if !processing_on {
        out.push("Soundstage processing is switched off (Soundstage EQ page), so the correction is not applied.".into());
    }
    let same = headset.model.is_some() && headset.model.as_deref() == effective;
    match c.measured_mode {
        MeasuredMode::Unknown => out.push("You have not said which noise control mode this correction was measured in. Noise cancelling and ambient sound change the headphones' sound, so it may fit only one mode.".into()),
        MeasuredMode::Wired => out.push("This correction was measured through the headphone cable. Soundstage plays over Bluetooth, where the headphones may sound different.".into()),
        m => {
            let want = m.noise_code().unwrap_or("off");
            if same {
                match headset.noise {
                    Some(now) if now != want => out.push(format!("This correction was measured with {}, but the headphones are set to {}. It fits only the mode it was measured in.", m.label(), noise_label(now))),
                    Some(_) => {}
                    None => out.push(format!(
                        "This correction was measured with {}. Soundstage cannot read the headphones' noise control mode here ({}), so check that it matches.",
                        m.label(),
                        headset.noise_unreadable.as_deref().unwrap_or("not available").trim_end_matches('.')
                    )),
                }
            } else {
                out.push(format!("This correction was measured with {}; it fits only that mode.", m.label()));
            }
        }
    }
    if same {
        if let Some(false) = headset.eq_flat {
            out.push(format!(
                "The headphones' own equaliser is set to {} (not flat). The correction was made for the headphones' sound as measured; with a different headphone EQ it will not fit. Check which setting the source used.",
                headset.eq_preset.as_deref().unwrap_or("a custom curve")
            ));
        }
    }
    out
}

/// The `correction` event and every `correction.*` reply.
pub struct StateView<'a> {
    pub config: &'a HeadphoneCorrectionConfig,
    pub detected: Option<&'a Detection>,
    pub headset: &'a HeadsetSound,
    pub processing_on: bool,
    pub compare: bool,
    /// "Use Soundstage defaults" is on: no correction plays; the stored ones are kept.
    pub defaults_on: bool,
}

impl StateView<'_> {
    pub fn to_json(&self) -> Value {
        let cfg = self.config;
        let detected_id = self.detected.map(|d| d.model.as_str());
        let effective = cfg.effective(detected_id);
        let applied = cfg.applied(detected_id);
        let mut notes = notes(
            applied,
            effective.as_deref(),
            self.headset,
            self.processing_on,
        );
        if self.defaults_on && applied.is_some() {
            notes.insert(0, "Soundstage defaults are on, so no correction plays. Your corrections and choices are kept and come back when you switch the defaults off.".into());
        }
        let models: Vec<Value> = correction::MODELS
            .iter()
            .map(|m| {
                let c = cfg.models.get(m.id);
                json!({
                    "id": m.id,
                    "builtIn": m.built_in,
                    "shareable": false,
                    "note": correction::no_data_note(m.id),
                    "published": m.published,
                    "correction": c.map(|c| c.to_json()),
                })
            })
            .collect();
        json!({
            "supported": true,
            "model": cfg.model,
            "manual": cfg.manual(),
            "detected": self.detected.map(|d| json!({ "model": d.model, "from": d.from, "name": d.name })),
            "effective": effective,
            "active": applied.is_some() && self.processing_on && !self.compare && !self.defaults_on,
            "compare": self.compare,
            "defaultsOn": self.defaults_on,
            "processingEnabled": self.processing_on,
            "headset": self.headset.to_json(),
            "notes": notes,
            "models": models,
            "otherModels": cfg.models.keys().filter(|k| correction::model_info(k).is_none()).collect::<Vec<_>>(),
            "formats": ["ParametricEQ", "FixedBandEQ", "GraphicEQ"],
            "measuredModes": ["unknown", "nc", "ambient", "off", "wired"],
            "maxFileBytes": correction::MAX_FILE_BYTES,
            "latencyMs": 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::fx::correction::{parse, tests::PARAMETRIC};

    fn with(models: &[(&str, bool)]) -> HeadphoneCorrectionConfig {
        let mut c = HeadphoneCorrectionConfig::default();
        for (id, on) in models {
            let mut corr = parse(PARAMETRIC, id).unwrap();
            corr.enabled = *on;
            c.models.insert(id.to_string(), corr);
        }
        c
    }

    #[test]
    fn auto_follows_the_detected_model_and_a_hand_choice_wins() {
        let mut c = with(&[("WH-1000XM5", true), ("WH-1000XM4", false)]);
        assert_eq!(
            c.effective(Some("WH-1000XM5")).as_deref(),
            Some("WH-1000XM5")
        );
        assert!(c.applied(Some("WH-1000XM5")).is_some());
        assert!(c.applied(Some("WH-1000XM4")).is_none(), "switched off");
        assert!(
            c.applied(Some("WH-1000XM6")).is_none(),
            "no correction imported"
        );
        assert!(c.applied(None).is_none());
        c.model = "WH-1000XM5".into();
        assert!(c.manual());
        assert!(
            c.applied(Some("WH-1000XM6")).is_some(),
            "the hand choice wins over detection"
        );
        assert!(c.applied(None).is_some());
        c.model = NONE.into();
        assert!(c.applied(Some("WH-1000XM5")).is_none());
    }

    #[test]
    fn detection_prefers_the_output_device() {
        let xm4 = Model::Wh1000Xm4;
        let d = detect(Some("Headphones (WH-1000XM5)"), Some((&xm4, "WH-1000XM4"))).unwrap();
        assert_eq!((d.model.as_str(), d.from), ("WH-1000XM5", "output"));
        let d = detect(
            Some("Speakers (Realtek(R) Audio)"),
            Some((&xm4, "WH-1000XM4")),
        )
        .unwrap();
        assert_eq!((d.model.as_str(), d.from), ("WH-1000XM4", "headphones"));
        assert!(
            detect(Some("Headphones (WF-1000XM5)"), None).is_none(),
            "not a table model"
        );
        assert!(detect(
            None,
            Some((&Model::OtherSony("WF-1000XM5".into()), "WF-1000XM5"))
        )
        .is_none());
        assert!(detect(None, None).is_none());
    }

    #[test]
    fn choices_are_checked() {
        assert_eq!(check_choice("Auto").unwrap(), "auto");
        assert_eq!(check_choice("none").unwrap(), "none");
        assert_eq!(check_choice("WH-1000XM6").unwrap(), "WH-1000XM6");
        assert_eq!(check_choice("wh1000xm4").unwrap(), "WH-1000XM4");
        assert!(check_choice("WF-1000XM5").is_err());
        assert!(check_choice("").is_err());
        assert!(check_choice("My WH-1000XM5 in the office with a long name").is_err());
    }

    #[test]
    fn sanitize_repairs_and_keeps_unknown_models() {
        let mut c = with(&[("wh1000xm5", true), ("WH-1000XM9", true)]);
        let mut bad = parse(PARAMETRIC, "x").unwrap();
        bad.filters[0].q = 0.0;
        c.models.insert("WH-1000XM4".into(), bad);
        c.models
            .insert("\u{7}".into(), parse(PARAMETRIC, "x").unwrap());
        c.model = "speakers".into();
        c.version = 0;
        assert!(c.sanitize());
        assert_eq!(c.model, "auto");
        assert_eq!(c.version, CONFIG_VERSION);
        let keys: Vec<&str> = c.models.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            vec!["WH-1000XM5", "WH-1000XM9"],
            "canonical id, invalid ones dropped, a future model kept"
        );
        assert!(!c.sanitize(), "a clean config stays as it is");
        // a future model is never applied, even chosen by hand (a choice must be a table model)
        c.model = "WH-1000XM9".into();
        c.sanitize();
        assert_eq!(c.model, "auto");
        // a newer format number is kept
        c.version = 5;
        c.sanitize();
        assert_eq!(c.version, 5);
    }

    fn headset(model: &str, noise: Option<&'static str>, flat: Option<bool>) -> HeadsetSound {
        HeadsetSound {
            model: Some(model.into()),
            noise,
            noise_unreadable: noise
                .is_none()
                .then(|| "Not verified on this model.".to_string()),
            eq_flat: flat,
            eq_preset: flat.map(|f| if f { "Off".into() } else { "Heavy".into() }),
        }
    }

    #[test]
    fn notes_say_what_does_not_match_or_cannot_be_checked() {
        let mut c = parse(PARAMETRIC, "x").unwrap();
        let none = HeadsetSound::default();
        assert!(notes(None, None, &none, true).is_empty());
        let n = notes(Some(&c), Some("WH-1000XM6"), &none, true);
        assert!(n.len() == 1 && n[0].contains("have not said"), "{:?}", n);
        c.measured_mode = MeasuredMode::NoiseCancelling;
        assert!(
            notes(
                Some(&c),
                Some("WH-1000XM6"),
                &headset("WH-1000XM6", Some("nc"), Some(true)),
                true
            )
            .is_empty(),
            "matching mode and flat EQ: nothing to say"
        );
        let n = notes(
            Some(&c),
            Some("WH-1000XM6"),
            &headset("WH-1000XM6", Some("ambient"), Some(false)),
            true,
        );
        assert!(
            n.iter().any(|t| t.contains("set to ambient sound on"))
                && n.iter().any(|t| t.contains("Heavy")),
            "{:?}",
            n
        );
        let n = notes(
            Some(&c),
            Some("WH-1000XM5"),
            &headset("WH-1000XM5", None, None),
            true,
        );
        assert!(
            n.len() == 1 && n[0].contains("cannot read") && n[0].contains("Not verified"),
            "{:?}",
            n
        );
        // another model connected than the one corrected: its mode is not compared
        let n = notes(
            Some(&c),
            Some("WH-1000XM4"),
            &headset("WH-1000XM6", Some("ambient"), Some(false)),
            true,
        );
        assert!(
            n.len() == 1 && n[0].contains("fits only that mode"),
            "{:?}",
            n
        );
        c.measured_mode = MeasuredMode::Wired;
        assert!(notes(Some(&c), Some("WH-1000XM6"), &none, true)[0].contains("cable"));
        assert!(notes(Some(&c), Some("WH-1000XM6"), &none, false)[0].contains("switched off"));
    }

    #[test]
    fn headset_sound_respects_the_capability_table() {
        use crate::hal::{DeviceSnapshot, EqPreset, EqState, NoiseMode, NoiseState};
        let s = DeviceSnapshot {
            noise: NoiseState {
                supported: true,
                mode: NoiseMode::Ambient,
                ..Default::default()
            },
            eq: EqState {
                supported: true,
                preset: 0x30,
                bands: vec![6, 8, 6],
                centre: 6,
                presets: vec![
                    EqPreset {
                        value: 0,
                        name: "Off".into(),
                    },
                    EqPreset {
                        value: 0x30,
                        name: "Heavy".into(),
                    },
                ],
            },
            ..Default::default()
        };
        let xm6 = headset_sound(&Model::Wh1000Xm6, &s, false);
        assert_eq!(xm6.noise, Some("ambient"));
        assert_eq!(
            (xm6.eq_flat, xm6.eq_preset.as_deref()),
            (Some(false), Some("Heavy"))
        );
        // the XM5's controls are not verified: nothing is read unless the user allowed it
        let xm5 = headset_sound(&Model::Wh1000Xm5, &s, false);
        assert!(xm5.noise.is_none() && xm5.eq_flat.is_none());
        assert!(xm5.noise_unreadable.unwrap().contains("Not verified"));
        let xm5 = headset_sound(&Model::Wh1000Xm5, &s, true);
        assert_eq!(xm5.noise, Some("ambient"));
        let mut flat = s.clone();
        flat.eq.preset = 0;
        assert_eq!(
            headset_sound(&Model::Wh1000Xm6, &flat, false).eq_flat,
            Some(true)
        );
    }

    #[test]
    fn state_lists_every_model_and_says_no_data_is_built_in() {
        let cfg = with(&[("WH-1000XM5", true)]);
        let det = Detection {
            model: "WH-1000XM5".into(),
            from: "output",
            name: "Headphones (WH-1000XM5)".into(),
        };
        let hs = HeadsetSound::default();
        let v = StateView {
            config: &cfg,
            detected: Some(&det),
            headset: &hs,
            processing_on: true,
            compare: false,
            defaults_on: false,
        }
        .to_json();
        assert_eq!(v["effective"], "WH-1000XM5");
        assert_eq!(v["active"], true);
        let models = v["models"].as_array().unwrap();
        assert_eq!(models.len(), 3);
        for m in models {
            assert_eq!(m["builtIn"], false);
            assert!(m["note"]
                .as_str()
                .unwrap()
                .contains("No shareable measurement"));
        }
        let xm5 = models.iter().find(|m| m["id"] == "WH-1000XM5").unwrap();
        assert_eq!(xm5["correction"]["format"], "ParametricEQ");
        assert_eq!(xm5["correction"]["filters"].as_array().unwrap().len(), 4);
        assert_eq!(xm5["correction"]["curve"].as_array().unwrap().len(), 48);
        let v = StateView {
            config: &cfg,
            detected: Some(&det),
            headset: &hs,
            processing_on: true,
            compare: true,
            defaults_on: false,
        }
        .to_json();
        assert_eq!(v["active"], false);
        // "Use Soundstage defaults": not applied, kept, and said so
        let v = StateView {
            config: &cfg,
            detected: Some(&det),
            headset: &hs,
            processing_on: true,
            compare: false,
            defaults_on: true,
        }
        .to_json();
        assert_eq!(
            (v["active"].clone(), v["defaultsOn"].clone()),
            (json!(false), json!(true))
        );
        assert!(v["notes"][0]
            .as_str()
            .unwrap()
            .contains("Soundstage defaults are on"));
        assert!(
            v["models"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| !m["correction"].is_null()),
            "the correction is still listed"
        );
    }
}

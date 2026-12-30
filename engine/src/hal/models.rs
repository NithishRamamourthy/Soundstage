//! Which headphone model a device is, and what this codebase implements and has evidence
//! for on each model.
//!
//! The evidence rule: a feature is "supported" on a model only where the message layout in
//! this codebase is known to be the one that model uses. The Sony protocol code was written
//! and checked against the WH-1000XM6's published protocol tables, so the XM6 is the only
//! model with supported control features. For the WH-1000XM5 and WH-1000XM4 the codebase
//! has evidence only for the transport (the same RFCOMM control service, "XM4 and later"
//! in sony/link.rs) and, for the XM5, for the head tracker's axis convention (from the
//! ported sony-head-tracker). Every control message on those models is therefore
//! "unverified": shown, but disabled until someone verifies it on hardware (or the user
//! opts in to unverified controls).

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Model {
    Wh1000Xm6,
    Wh1000Xm5,
    Wh1000Xm4,
    /// Another Sony headset the name check recognises (WF-, WI-, LinkBuds, ...).
    OtherSony(String),
    Unknown,
}

impl Model {
    pub fn id(&self) -> &str {
        match self {
            Model::Wh1000Xm6 => "WH-1000XM6",
            Model::Wh1000Xm5 => "WH-1000XM5",
            Model::Wh1000Xm4 => "WH-1000XM4",
            Model::OtherSony(name) => name,
            Model::Unknown => "unknown",
        }
    }

    /// Whether the compatibility table has a row for this model.
    pub fn in_table(&self) -> bool {
        matches!(self, Model::Wh1000Xm6 | Model::Wh1000Xm5 | Model::Wh1000Xm4)
    }
}

impl fmt::Display for Model {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.id())
    }
}

/// The model a name refers to: the model string the headset reports, or its Bluetooth name
/// (which users can rename, and which may carry prefixes such as "LE_"). Spaces, hyphens
/// and underscores are ignored, so "WH1000XM5" and "wh-1000xm5" match too.
pub fn detect(name: &str) -> Model {
    let squashed: String = name
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '_'))
        .flat_map(char::to_uppercase)
        .collect();
    // Longest names first is not needed: the three table models never contain each other.
    for (key, model) in [
        ("WH1000XM6", Model::Wh1000Xm6),
        ("WH1000XM5", Model::Wh1000Xm5),
        ("WH1000XM4", Model::Wh1000Xm4),
    ] {
        if let Some(i) = squashed.find(key) {
            // "WH1000XM40" would be another product: the model number must end here.
            let next = squashed[i + key.len()..].chars().next();
            if !next.map(|c| c.is_ascii_digit()).unwrap_or(false) {
                return model;
            }
        }
    }
    let upper = name.trim().to_uppercase();
    let sony_prefix = ["WH-", "WF-", "WI-"]
        .iter()
        .any(|p| upper.starts_with(p) || upper.contains(&format!("_{}", p)));
    if sony_prefix || upper.contains("LINKBUDS") || upper.contains("ULT WEAR") {
        return Model::OtherSony(name.trim().to_string());
    }
    Model::Unknown
}

/// The model of a connected headset: what it reports about itself wins over its Bluetooth
/// name.
pub fn identify(reported: Option<&str>, bluetooth_name: Option<&str>) -> Model {
    let from_report = reported.map(detect).unwrap_or(Model::Unknown);
    if from_report.in_table() {
        return from_report;
    }
    let from_name = bluetooth_name.map(detect).unwrap_or(Model::Unknown);
    if from_name.in_table() {
        return from_name;
    }
    match (from_report, from_name) {
        (Model::OtherSony(n), _) | (_, Model::OtherSony(n)) => Model::OtherSony(n),
        _ => Model::Unknown,
    }
}

/// Every feature the abstraction knows about, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Feature {
    Battery,
    Codec,
    Firmware,
    NoiseControl,
    AmbientLevel,
    FocusOnVoice,
    AutoAmbient,
    Equalizer,
    EqPresets,
    Dsee,
    SpeakToChat,
    PauseWhenRemoved,
    AutoPowerOff,
    ConnectionPriority,
    Volume,
    NamedSwitches,
    Multipoint,
    TouchControls,
    HeadTracking,
    ListeningMode,
    NoiseButton,
    VoiceAssistant,
    PowerOff,
    FirmwareUpdate,
}

pub const ALL_FEATURES: [Feature; 24] = [
    Feature::Battery,
    Feature::Codec,
    Feature::Firmware,
    Feature::NoiseControl,
    Feature::AmbientLevel,
    Feature::FocusOnVoice,
    Feature::AutoAmbient,
    Feature::Equalizer,
    Feature::EqPresets,
    Feature::Dsee,
    Feature::SpeakToChat,
    Feature::PauseWhenRemoved,
    Feature::AutoPowerOff,
    Feature::ConnectionPriority,
    Feature::Volume,
    Feature::NamedSwitches,
    Feature::Multipoint,
    Feature::TouchControls,
    Feature::HeadTracking,
    Feature::ListeningMode,
    Feature::NoiseButton,
    Feature::VoiceAssistant,
    Feature::PowerOff,
    Feature::FirmwareUpdate,
];

impl Feature {
    pub fn id(self) -> &'static str {
        match self {
            Feature::Battery => "battery",
            Feature::Codec => "codec",
            Feature::Firmware => "firmware",
            Feature::NoiseControl => "noiseControl",
            Feature::AmbientLevel => "ambientLevel",
            Feature::FocusOnVoice => "focusOnVoice",
            Feature::AutoAmbient => "autoAmbient",
            Feature::Equalizer => "equalizer",
            Feature::EqPresets => "eqPresets",
            Feature::Dsee => "dsee",
            Feature::SpeakToChat => "speakToChat",
            Feature::PauseWhenRemoved => "pauseWhenRemoved",
            Feature::AutoPowerOff => "autoPowerOff",
            Feature::ConnectionPriority => "connectionPriority",
            Feature::Volume => "volume",
            Feature::NamedSwitches => "namedSwitches",
            Feature::Multipoint => "multipoint",
            Feature::TouchControls => "touchControls",
            Feature::HeadTracking => "headTracking",
            Feature::ListeningMode => "listeningMode",
            Feature::NoiseButton => "noiseButton",
            Feature::VoiceAssistant => "voiceAssistant",
            Feature::PowerOff => "powerOff",
            Feature::FirmwareUpdate => "firmwareUpdate",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Feature::Battery => "Battery level",
            Feature::Codec => "Codec reporting",
            Feature::Firmware => "Firmware version",
            Feature::NoiseControl => "Noise control modes",
            Feature::AmbientLevel => "Ambient sound level",
            Feature::FocusOnVoice => "Focus on voice",
            Feature::AutoAmbient => "Adaptive ambient level",
            Feature::Equalizer => "Headphone equalizer bands",
            Feature::EqPresets => "Headphone equalizer presets",
            Feature::Dsee => "DSEE upscaling",
            Feature::SpeakToChat => "Speak-to-chat",
            Feature::PauseWhenRemoved => "Pause when taken off",
            Feature::AutoPowerOff => "Automatic power off",
            Feature::ConnectionPriority => "Connection quality priority",
            Feature::Volume => "Headphone volume",
            Feature::NamedSwitches => "Device switches",
            Feature::Multipoint => "Multipoint (2 devices)",
            Feature::TouchControls => "Touch controls",
            Feature::HeadTracking => "Head tracking sensor",
            Feature::ListeningMode => "Listening mode",
            Feature::NoiseButton => "Noise control button",
            Feature::VoiceAssistant => "Voice assistant",
            Feature::PowerOff => "Power off",
            Feature::FirmwareUpdate => "Firmware update",
        }
    }

    /// Features the app only reads (no command changes them).
    pub fn read_only(self) -> bool {
        matches!(
            self,
            Feature::Battery | Feature::Codec | Feature::Firmware | Feature::HeadTracking
        )
    }
}

/// What the table says about a feature on a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapStatus {
    /// Implemented, with evidence that the message layout is this model's.
    Supported,
    /// Implemented for another model; not verified on this one.
    Unverified,
    /// Not implemented or not possible.
    Unsupported,
}

impl CapStatus {
    pub fn code(self) -> &'static str {
        match self {
            CapStatus::Supported => "supported",
            CapStatus::Unverified => "unverified",
            CapStatus::Unsupported => "unsupported",
        }
    }
}

pub const FIRMWARE_UPDATE_REASON: &str = "Not implemented: no documented, safe firmware update protocol is known. Update with Sony's own app.";
pub const NOT_VERIFIED_REASON: &str = "Not verified on this model";

/// The table entry for one model and feature: status and the evidence or reason.
pub fn table(model: &Model, feature: Feature) -> (CapStatus, &'static str) {
    if feature == Feature::FirmwareUpdate {
        return (CapStatus::Unsupported, FIRMWARE_UPDATE_REASON);
    }
    match model {
        Model::Wh1000Xm6 => match feature {
            Feature::HeadTracking => (CapStatus::Supported, "The head tracker was written for this model's Android Head Tracker sensor."),
            // Written from the published tables but never tried on a headset by this project;
            // a wrong listening mode command can restart the headphones.
            Feature::ListeningMode | Feature::NoiseButton | Feature::VoiceAssistant => (CapStatus::Unverified, NOT_VERIFIED_REASON),
            Feature::Multipoint | Feature::TouchControls => (CapStatus::Supported, "Read from the switch the headset names itself, when it reports one."),
            _ => (CapStatus::Supported, "Written and checked against this model's published protocol tables."),
        },
        Model::Wh1000Xm5 => match feature {
            Feature::HeadTracking => (CapStatus::Supported, "The ported sony-head-tracker documents its axis convention as correct for the WH-1000XM5 and later; detected at runtime."),
            _ => (CapStatus::Unverified, NOT_VERIFIED_REASON),
        },
        Model::Wh1000Xm4 => match feature {
            Feature::HeadTracking => (CapStatus::Unverified, "Not verified on this model: no head tracking sensor is documented for it in this codebase."),
            _ => (CapStatus::Unverified, NOT_VERIFIED_REASON),
        },
        Model::OtherSony(_) | Model::Unknown => (CapStatus::Unverified, "Model not in the compatibility table; not verified on this model"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_are_detected_from_names() {
        assert_eq!(detect("WH-1000XM6"), Model::Wh1000Xm6);
        assert_eq!(detect("wh-1000xm5"), Model::Wh1000Xm5);
        assert_eq!(detect("LE_WH-1000XM4"), Model::Wh1000Xm4);
        assert_eq!(detect("WH1000XM5"), Model::Wh1000Xm5);
        assert_eq!(detect("Nithish's WH-1000XM6"), Model::Wh1000Xm6);
        assert_eq!(detect("WH 1000 XM6"), Model::Wh1000Xm6);
        // Not a table model even though it starts the same way.
        assert_eq!(
            detect("WH-1000XM40"),
            Model::OtherSony("WH-1000XM40".into())
        );
        assert_eq!(detect("WF-1000XM5"), Model::OtherSony("WF-1000XM5".into()));
        assert_eq!(detect("LinkBuds S"), Model::OtherSony("LinkBuds S".into()));
        assert_eq!(detect("ULT WEAR"), Model::OtherSony("ULT WEAR".into()));
        assert_eq!(detect("AirPods Pro"), Model::Unknown);
        assert_eq!(detect(""), Model::Unknown);
    }

    #[test]
    fn the_reported_model_wins_over_the_bluetooth_name() {
        assert_eq!(
            identify(Some("WH-1000XM6"), Some("WH-1000XM5")),
            Model::Wh1000Xm6
        );
        assert_eq!(identify(None, Some("WH-1000XM5")), Model::Wh1000Xm5);
        assert_eq!(
            identify(Some("garbled"), Some("My headphones WH-1000XM4")),
            Model::Wh1000Xm4
        );
        assert_eq!(
            identify(Some("WF-1000XM5"), Some("Earbuds")),
            Model::OtherSony("WF-1000XM5".into())
        );
        assert_eq!(identify(None, None), Model::Unknown);
    }

    #[test]
    fn only_the_xm6_has_supported_controls() {
        for f in ALL_FEATURES {
            let (xm6, _) = table(&Model::Wh1000Xm6, f);
            if f == Feature::FirmwareUpdate {
                assert_eq!(xm6, CapStatus::Unsupported);
            } else if matches!(
                f,
                Feature::ListeningMode | Feature::NoiseButton | Feature::VoiceAssistant
            ) {
                assert_eq!(xm6, CapStatus::Unverified, "{:?}", f);
            } else {
                assert_eq!(xm6, CapStatus::Supported, "{:?}", f);
            }
            for m in [
                Model::Wh1000Xm5,
                Model::Wh1000Xm4,
                Model::Unknown,
                Model::OtherSony("WF-1000XM5".into()),
            ] {
                let (s, reason) = table(&m, f);
                if f == Feature::FirmwareUpdate {
                    assert_eq!(s, CapStatus::Unsupported);
                } else if f == Feature::HeadTracking && m == Model::Wh1000Xm5 {
                    assert_eq!(s, CapStatus::Supported);
                } else {
                    assert_eq!(s, CapStatus::Unverified, "{:?} {:?}", m, f);
                    assert!(reason.contains("ot verified"), "{}", reason);
                }
            }
        }
    }

    #[test]
    fn feature_ids_are_unique() {
        let mut ids: Vec<&str> = ALL_FEATURES.iter().map(|f| f.id()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), ALL_FEATURES.len());
    }
}

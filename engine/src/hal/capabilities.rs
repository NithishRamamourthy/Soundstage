//! Capability resolution: the per-model table (models.rs) combined with what the connected
//! headset actually reported, and the gate that keeps unverified controls disabled.

use super::models::{table, CapStatus, Feature, Model, ALL_FEATURES, NOT_VERIFIED_REASON};
use super::DeviceSnapshot;
use serde_json::{json, Value};

/// One row of the capability table the app shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Capability {
    pub feature: Feature,
    pub status: CapStatus,
    /// Whether the app may use (send or show as working) this feature now.
    pub enabled: bool,
    /// What the headset reported: Some(true) it reported the feature, Some(false) it was
    /// asked and did not, None not known (not connected, or not detectable by reading).
    pub reported: Option<bool>,
    pub reason: String,
}

impl Capability {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.feature.id(),
            "label": self.feature.label(),
            "status": self.status.code(),
            "enabled": self.enabled,
            "reported": self.reported,
            "readOnly": self.feature.read_only(),
            "reason": self.reason,
        })
    }
}

/// Whether a connected headset reported a feature. `head_tracking` is the tracker's own
/// runtime evidence (Some(true) while it streams from a sensor).
pub fn reported(feature: Feature, s: &DeviceSnapshot, head_tracking: Option<bool>) -> Option<bool> {
    Some(match feature {
        Feature::Battery => s.battery.is_some(),
        Feature::Codec => s.codec_reported,
        Feature::Firmware => s.firmware.is_some(),
        Feature::NoiseControl | Feature::AmbientLevel | Feature::FocusOnVoice => s.noise.supported,
        Feature::AutoAmbient => s.noise.auto_ambient_supported,
        Feature::Equalizer => s.eq.supported && !s.eq.bands.is_empty(),
        Feature::EqPresets => s.eq.supported,
        Feature::Dsee => s.dsee.is_some(),
        Feature::SpeakToChat => s.speak_to_chat.is_some(),
        Feature::PauseWhenRemoved => s.pause_when_removed.is_some(),
        Feature::AutoPowerOff => s.auto_power_off.is_some(),
        Feature::ConnectionPriority => s.connection_priority.is_some(),
        Feature::Volume => s.volume.is_some(),
        Feature::NamedSwitches => !s.switches.is_empty(),
        Feature::Multipoint => s.switch_named("MULTIPOINT_SETTING").is_some(),
        Feature::TouchControls => s.switch_named("TOUCH_PANEL_SETTING").is_some(),
        Feature::HeadTracking => return head_tracking.filter(|on| *on),
        Feature::ListeningMode => s.listening.is_some(),
        Feature::NoiseButton => s.noise_button.is_some(),
        Feature::VoiceAssistant => s.voice_assistant.is_some(),
        // A command with nothing to read back, and something that does not exist.
        Feature::PowerOff | Feature::FirmwareUpdate => return None,
    })
}

/// Resolves one feature. `snapshot` is None when no headset is connected.
pub fn resolve_one(
    model: &Model,
    feature: Feature,
    snapshot: Option<&DeviceSnapshot>,
    head_tracking: Option<bool>,
    allow_unverified: bool,
) -> Capability {
    let (status, why) = table(model, feature);
    let reported = snapshot.and_then(|s| reported(feature, s, head_tracking));
    let connected = snapshot.is_some();
    let (enabled, reason) = match status {
        CapStatus::Unsupported => (false, why.to_string()),
        CapStatus::Supported => match reported {
            Some(true) => (true, format!("Reported by the headphones. {}", why)),
            Some(false) => (false, "The headphones did not report this feature (it may be off, or missing in this firmware).".to_string()),
            None if feature == Feature::HeadTracking => (false, format!("{} Shown as available once the sensor streams while audio runs.", why)),
            None if connected => (true, why.to_string()),
            None => (false, format!("{} Connect the headphones to use it.", why)),
        },
        CapStatus::Unverified => {
            let evidence = match reported {
                Some(true) => " The headphones answered in the layout this app reads, but that is not proof the commands behave the same.",
                Some(false) => " The headphones did not report it either.",
                None => "",
            };
            let usable = allow_unverified && connected && reported != Some(false) && !(feature == Feature::HeadTracking && reported != Some(true));
            let suffix = if usable { " Enabled because unverified controls are allowed." } else { "" };
            let base = if why == NOT_VERIFIED_REASON { format!("{}.", NOT_VERIFIED_REASON) } else { format!("{}.", why.trim_end_matches('.')) };
            (usable, format!("{}{}{}", base, evidence, suffix))
        }
    };
    Capability {
        feature,
        status,
        enabled,
        reported,
        reason,
    }
}

/// The whole capability table for a model and (optionally) a connected headset.
pub fn resolve(
    model: &Model,
    snapshot: Option<&DeviceSnapshot>,
    head_tracking: Option<bool>,
    allow_unverified: bool,
) -> Vec<Capability> {
    ALL_FEATURES
        .iter()
        .map(|&f| resolve_one(model, f, snapshot, head_tracking, allow_unverified))
        .collect()
}

/// Error code of the `error` event for a control refused because it is not verified on
/// the connected model (and unverified controls are not allowed). The classic engine sends
/// the same code (HeadphoneModels.cs).
pub const UNVERIFIED_CONTROL: &str = "unverified_control";
/// Error code for a control the model does not support at all.
pub const UNSUPPORTED_CONTROL: &str = "unsupported";

/// Why a control command was not sent: an error code and the message for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
}

/// Whether a control command for `feature` may be sent to this model. Only the model
/// table decides (not what the headset reported), so a supported model behaves exactly
/// as before: the backend itself refuses features the headset never reported.
pub fn check(model: &Model, feature: Feature, allow_unverified: bool) -> Result<(), Refusal> {
    match table(model, feature) {
        (CapStatus::Supported, _) => Ok(()),
        (CapStatus::Unverified, _) if allow_unverified => Ok(()),
        (CapStatus::Unverified, why) => Err(Refusal {
            code: UNVERIFIED_CONTROL,
            message: format!(
                "{} ({}). Allow unverified controls on the Devices page to try it anyway.",
                why.trim_end_matches('.'),
                model
            ),
        }),
        (CapStatus::Unsupported, why) => Err(Refusal {
            code: UNSUPPORTED_CONTROL,
            message: why.to_string(),
        }),
    }
}

/// `check` with the message only.
pub fn gate(model: &Model, feature: Feature, allow_unverified: bool) -> Result<(), String> {
    check(model, feature, allow_unverified).map_err(|r| r.message)
}

/// Every `hp.*` command both engines have that changes a headset setting, in a fixed order
/// (the self-test prints the gate's answer for each, and the classic engine prints the same
/// list). The classic engine does not have `RUST_CONTROL_COMMANDS`.
pub const CONTROL_COMMANDS: [&str; 13] = [
    "hp.noise",
    "hp.toggleNoise",
    "hp.setNoiseMode",
    "hp.eqPreset",
    "hp.eqBands",
    "hp.speakToChat",
    "hp.dsee",
    "hp.pauseWhenRemoved",
    "hp.priority",
    "hp.autoPowerOff",
    "hp.volume",
    "hp.switch",
    "hp.powerOff",
];

/// The `hp.*` commands that change a headset setting and that only this engine has.
#[cfg(test)]
const RUST_CONTROL_COMMANDS: [&str; 3] =
    ["hp.listeningMode", "hp.noiseButton", "hp.voiceAssistant"];

/// The feature an `hp.*` command changes, for the gate. None for commands that change no
/// headset setting (hp.connect).
pub fn feature_of_command(cmd: &str) -> Option<Feature> {
    Some(match cmd {
        "hp.noise" | "hp.toggleNoise" | "hp.setNoiseMode" => Feature::NoiseControl,
        "hp.eqPreset" => Feature::EqPresets,
        "hp.eqBands" => Feature::Equalizer,
        "hp.speakToChat" => Feature::SpeakToChat,
        "hp.dsee" => Feature::Dsee,
        "hp.pauseWhenRemoved" => Feature::PauseWhenRemoved,
        "hp.priority" => Feature::ConnectionPriority,
        "hp.autoPowerOff" => Feature::AutoPowerOff,
        "hp.volume" => Feature::Volume,
        "hp.switch" => Feature::NamedSwitches,
        "hp.powerOff" => Feature::PowerOff,
        "hp.listeningMode" => Feature::ListeningMode,
        "hp.noiseButton" => Feature::NoiseButton,
        "hp.voiceAssistant" => Feature::VoiceAssistant,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hal::{DeviceSwitch, EqState, NoiseState};

    fn xm6_snapshot() -> DeviceSnapshot {
        DeviceSnapshot {
            model: Some("WH-1000XM6".into()),
            firmware: Some("1.0".into()),
            battery: Some(80),
            codec_reported: true,
            codec: Some("LDAC".into()),
            noise: NoiseState {
                supported: true,
                auto_ambient_supported: true,
                ambient_level: 10,
                ..Default::default()
            },
            eq: EqState {
                supported: true,
                bands: vec![6; 10],
                centre: 6,
                ..Default::default()
            },
            speak_to_chat: Some(false),
            dsee: Some(true),
            pause_when_removed: Some(true),
            auto_power_off: Some(0x11),
            connection_priority: Some(0),
            volume: Some(15),
            switches: vec![DeviceSwitch {
                slot: 0xD1,
                raw_name: Some("MULTIPOINT_SETTING".into()),
                name: None,
                on: Some(true),
            }],
            ..Default::default()
        }
    }

    fn find(caps: &[Capability], f: Feature) -> &Capability {
        caps.iter().find(|c| c.feature == f).unwrap()
    }

    #[test]
    fn xm6_features_follow_what_the_headset_reported() {
        let s = xm6_snapshot();
        let caps = resolve(&Model::Wh1000Xm6, Some(&s), None, false);
        assert_eq!(caps.len(), ALL_FEATURES.len());
        for f in [
            Feature::Battery,
            Feature::NoiseControl,
            Feature::Equalizer,
            Feature::Multipoint,
            Feature::Volume,
        ] {
            let c = find(&caps, f);
            assert_eq!(c.status, CapStatus::Supported);
            assert!(c.enabled, "{:?}", f);
            assert_eq!(c.reported, Some(true));
        }
        // No touch-panel switch was reported: supported model, but not usable.
        let touch = find(&caps, Feature::TouchControls);
        assert_eq!(touch.status, CapStatus::Supported);
        assert!(!touch.enabled);
        assert_eq!(touch.reported, Some(false));
        // Power off cannot be read back, so it is enabled while connected.
        assert!(find(&caps, Feature::PowerOff).enabled);
        let fw = find(&caps, Feature::FirmwareUpdate);
        assert_eq!(fw.status, CapStatus::Unsupported);
        assert!(!fw.enabled);
    }

    #[test]
    fn head_tracking_needs_the_sensor_streaming() {
        let s = xm6_snapshot();
        assert!(
            !resolve_one(
                &Model::Wh1000Xm6,
                Feature::HeadTracking,
                Some(&s),
                None,
                false
            )
            .enabled
        );
        assert!(
            !resolve_one(
                &Model::Wh1000Xm6,
                Feature::HeadTracking,
                Some(&s),
                Some(false),
                false
            )
            .enabled
        );
        let on = resolve_one(
            &Model::Wh1000Xm6,
            Feature::HeadTracking,
            Some(&s),
            Some(true),
            false,
        );
        assert!(on.enabled);
        assert_eq!(on.reported, Some(true));
        // XM4: unverified, and stays off even with unverified controls allowed unless the
        // sensor actually streams.
        assert!(
            !resolve_one(
                &Model::Wh1000Xm4,
                Feature::HeadTracking,
                Some(&s),
                None,
                true
            )
            .enabled
        );
        assert!(
            resolve_one(
                &Model::Wh1000Xm4,
                Feature::HeadTracking,
                Some(&s),
                Some(true),
                true
            )
            .enabled
        );
    }

    #[test]
    fn unverified_models_stay_disabled_unless_allowed() {
        let s = xm6_snapshot();
        for m in [Model::Wh1000Xm5, Model::Wh1000Xm4, Model::Unknown] {
            let caps = resolve(&m, Some(&s), None, false);
            let noise = find(&caps, Feature::NoiseControl);
            assert_eq!(noise.status, CapStatus::Unverified);
            assert!(!noise.enabled);
            assert!(noise.reason.contains("ot verified"));
            let allowed = resolve(&m, Some(&s), None, true);
            assert!(find(&allowed, Feature::NoiseControl).enabled);
            // Never enabled when the headset did not report it, allowed or not.
            assert!(!find(&allowed, Feature::TouchControls).enabled);
            assert!(!find(&allowed, Feature::FirmwareUpdate).enabled);
        }
    }

    #[test]
    fn nothing_is_enabled_without_a_connection() {
        for m in [Model::Wh1000Xm6, Model::Wh1000Xm5] {
            for c in resolve(&m, None, None, true) {
                assert!(!c.enabled, "{:?} {:?}", m, c.feature);
                assert_eq!(c.reported, None);
            }
        }
        assert_eq!(
            resolve_one(&Model::Wh1000Xm6, Feature::Battery, None, None, false).status,
            CapStatus::Supported
        );
    }

    #[test]
    fn the_gate_only_looks_at_the_model_table() {
        assert!(gate(&Model::Wh1000Xm6, Feature::NoiseControl, false).is_ok());
        assert!(gate(&Model::Wh1000Xm6, Feature::PowerOff, false).is_ok());
        let e = gate(&Model::Wh1000Xm5, Feature::NoiseControl, false).unwrap_err();
        assert!(e.contains("Not verified on this model"), "{}", e);
        assert!(e.contains("WH-1000XM5"));
        assert!(gate(&Model::Wh1000Xm5, Feature::NoiseControl, true).is_ok());
        assert!(gate(&Model::Wh1000Xm6, Feature::FirmwareUpdate, true).is_err());
    }

    #[test]
    fn every_headphone_command_maps_to_a_feature() {
        for cmd in CONTROL_COMMANDS {
            assert!(feature_of_command(cmd).is_some(), "{}", cmd);
        }
        assert!(feature_of_command("hp.connect").is_none());
        // Never tried on any headset: refused on every model until the user opts in.
        for cmd in RUST_CONTROL_COMMANDS {
            let f = feature_of_command(cmd).unwrap();
            assert!(check(&Model::Wh1000Xm6, f, false).is_err(), "{}", cmd);
            assert!(check(&Model::Wh1000Xm6, f, true).is_ok(), "{}", cmd);
        }
    }

    #[test]
    fn refusals_carry_an_error_code() {
        let r = check(&Model::Wh1000Xm4, Feature::Volume, false).unwrap_err();
        assert_eq!(r.code, UNVERIFIED_CONTROL);
        assert!(r.message.contains("WH-1000XM4"));
        assert_eq!(
            check(&Model::Wh1000Xm6, Feature::FirmwareUpdate, true)
                .unwrap_err()
                .code,
            UNSUPPORTED_CONTROL
        );
        // Every control command on an unverified model is refused with the same code.
        for m in [
            Model::Wh1000Xm5,
            Model::Wh1000Xm4,
            Model::OtherSony("WF-1000XM5".into()),
            Model::Unknown,
        ] {
            for cmd in CONTROL_COMMANDS {
                let f = feature_of_command(cmd).unwrap();
                assert_eq!(
                    check(&m, f, false).unwrap_err().code,
                    UNVERIFIED_CONTROL,
                    "{} {}",
                    m,
                    cmd
                );
                assert!(check(&m, f, true).is_ok());
                assert!(check(&Model::Wh1000Xm6, f, false).is_ok());
            }
        }
    }
}

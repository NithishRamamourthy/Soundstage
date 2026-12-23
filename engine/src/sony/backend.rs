//! The Sony backend of the hardware abstraction (hal/): maps the Sony control channel's
//! state and commands onto `hal::HeadphoneDevice`. Every command goes through the same
//! `SonyHeadphones` methods as before, so the bytes on the wire are unchanged.
//!
//! Protocol evidence (see docs/hardware-abstraction.md): the message layouts follow the
//! MIT-licensed SonyHeadphonesClient tables and were written against the WH-1000XM6.
//! Where models differ the code asks the headset (noise control layouts 0x19/0x17/0x15,
//! auto power off kinds, connection priority and volume kinds, named switches), but which
//! other models use which layout is not established here. This codebase does not read a
//! "support function" list from the headset; capability evidence is which queries the
//! headset answers.

use super::headphones::{NoiseMode as SonyNoise, SonyHeadphones, SonyState, EQ_PRESETS};
use crate::hal::{
    DeviceCallbacks, DeviceSnapshot, DeviceSwitch, EqPreset, EqState, HeadphoneDevice, NoiseMode,
    NoiseState,
};
use std::sync::Arc;

/// Sony codec codes as the codec reply reports them.
pub fn codec_name(c: i32) -> Option<&'static str> {
    Some(match c {
        0x01 => "SBC",
        0x02 => "AAC",
        0x10 => "LDAC",
        0x20 => "aptX",
        0x21 => "aptX HD",
        0x30 => "LC3",
        _ => return None,
    })
}

/// The headphones report internal names such as "TOUCH_PANEL_SETTING"; make them readable.
pub fn friendly(raw: &str) -> String {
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

fn to_sony(mode: NoiseMode) -> SonyNoise {
    match mode {
        NoiseMode::Off => SonyNoise::Off,
        NoiseMode::NoiseCancelling => SonyNoise::NoiseCancelling,
        NoiseMode::Ambient => SonyNoise::Ambient,
    }
}

fn from_sony(mode: SonyNoise) -> NoiseMode {
    match mode {
        SonyNoise::Off => NoiseMode::Off,
        SonyNoise::NoiseCancelling => NoiseMode::NoiseCancelling,
        SonyNoise::Ambient => NoiseMode::Ambient,
    }
}

/// The Sony state in vendor-neutral terms. Sony uses -1 for "not reported".
pub fn snapshot_of(s: &SonyState) -> DeviceSnapshot {
    let known = |v: i32| (v >= 0).then_some(v);
    DeviceSnapshot {
        model: s.model.clone(),
        firmware: s.firmware.clone(),
        battery: known(s.battery),
        charging: s.charging,
        codec_reported: s.codec >= 0,
        codec: codec_name(s.codec).map(str::to_string),
        noise: NoiseState {
            supported: s.noise_supported,
            mode: from_sony(s.noise),
            ambient_level: s.ambient_level,
            focus_on_voice: s.focus_on_voice,
            auto_ambient_supported: s.auto_ambient_supported,
            auto_ambient: s.auto_ambient,
        },
        eq: EqState {
            supported: s.eq_supported,
            preset: s.eq_preset,
            bands: s.eq_bands.clone(),
            centre: s.eq_centre,
            presets: EQ_PRESETS
                .iter()
                .map(|(v, n)| EqPreset {
                    value: *v,
                    name: n.to_string(),
                })
                .collect(),
        },
        speak_to_chat: s.speak_to_chat,
        dsee: s.dsee,
        pause_when_removed: s.pause_when_removed,
        auto_power_off: known(s.auto_power_off),
        auto_power_off_options: s.auto_power_off_options.clone(),
        connection_priority: known(s.connection_priority),
        volume: known(s.volume),
        switches: s
            .switches
            .iter()
            .map(|w| DeviceSwitch {
                slot: w.slot,
                raw_name: w.name.clone(),
                name: w.name.as_deref().map(friendly),
                on: w.on,
            })
            .collect(),
    }
}

impl HeadphoneDevice for SonyHeadphones {
    fn vendor(&self) -> &'static str {
        "sony"
    }
    fn fallback_name(&self) -> &'static str {
        "Sony headphones"
    }
    fn snapshot(&self) -> DeviceSnapshot {
        snapshot_of(&self.state())
    }
    fn refresh_battery(&self) {
        SonyHeadphones::refresh_battery(self)
    }
    fn set_noise(
        &self,
        mode: NoiseMode,
        ambient_level: i32,
        focus_on_voice: bool,
        auto_ambient: bool,
    ) -> bool {
        SonyHeadphones::set_noise(
            self,
            to_sony(mode),
            ambient_level,
            focus_on_voice,
            auto_ambient,
        )
    }
    fn set_eq_preset(&self, preset: i32) -> bool {
        SonyHeadphones::set_eq_preset(self, preset)
    }
    fn set_eq_bands(&self, steps: &[i32]) -> bool {
        SonyHeadphones::set_eq_bands(self, steps)
    }
    fn set_speak_to_chat(&self, on: bool) -> bool {
        SonyHeadphones::set_speak_to_chat(self, on)
    }
    fn set_dsee(&self, on: bool) -> bool {
        SonyHeadphones::set_dsee(self, on)
    }
    fn set_pause_when_removed(&self, on: bool) -> bool {
        SonyHeadphones::set_pause_when_removed(self, on)
    }
    fn set_switch(&self, slot: u8, on: bool) -> bool {
        SonyHeadphones::set_switch(self, slot, on)
    }
    fn set_auto_power_off(&self, code: i32) -> bool {
        SonyHeadphones::set_auto_power_off(self, code)
    }
    fn set_connection_priority(&self, priority: i32) -> bool {
        SonyHeadphones::set_connection_priority(self, priority)
    }
    fn set_volume(&self, volume: i32) -> bool {
        SonyHeadphones::set_volume(self, volume)
    }
    fn power_off(&self) -> bool {
        SonyHeadphones::power_off(self)
    }
    fn close(&self) {
        SonyHeadphones::close(self)
    }
}

/// Opens a Sony headset's control channel.
pub fn connect(address: u64, cb: DeviceCallbacks) -> Result<Arc<dyn HeadphoneDevice>, String> {
    let device = SonyHeadphones::connect(address, cb.changed, cb.disconnected, cb.trace)?;
    Ok(Arc::new(device))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sony::headphones::SonySwitch;

    #[test]
    fn unreported_values_map_to_none() {
        let snap = snapshot_of(&SonyState::default());
        assert_eq!(snap.battery, None);
        assert!(!snap.codec_reported);
        assert_eq!(snap.codec, None);
        assert_eq!(snap.auto_power_off, None);
        assert_eq!(snap.connection_priority, None);
        assert_eq!(snap.volume, None);
        assert!(!snap.noise.supported);
        assert_eq!(snap.eq.presets.len(), EQ_PRESETS.len());
    }

    #[test]
    fn reported_values_carry_over() {
        let s = SonyState {
            model: Some("WH-1000XM6".into()),
            battery: 0,
            charging: true,
            codec: 0x10,
            noise_supported: true,
            noise: SonyNoise::Ambient,
            auto_power_off: 0x11,
            volume: 0,
            switches: vec![SonySwitch {
                slot: 0xD2,
                name: Some("TOUCH_PANEL_SETTING".into()),
                on: Some(false),
            }],
            ..Default::default()
        };
        let snap = snapshot_of(&s);
        assert_eq!(snap.battery, Some(0));
        assert!(snap.charging);
        assert!(snap.codec_reported);
        assert_eq!(snap.codec.as_deref(), Some("LDAC"));
        assert_eq!(snap.noise.mode, NoiseMode::Ambient);
        assert_eq!(snap.auto_power_off, Some(0x11));
        assert_eq!(snap.volume, Some(0));
        assert_eq!(
            snap.switches[0].name.as_deref(),
            Some("Touch sensor control panel")
        );
        assert!(snap.switch_named("TOUCH_PANEL_SETTING").is_some());
        // An unknown codec code is still "reported", just without a name.
        let snap = snapshot_of(&SonyState {
            codec: 0x7F,
            ..Default::default()
        });
        assert!(snap.codec_reported);
        assert_eq!(snap.codec, None);
    }

    #[test]
    fn switch_names_are_readable() {
        assert_eq!(
            friendly("MULTIPOINT_SETTING"),
            "Connect to 2 devices at once"
        );
        assert_eq!(friendly("AUTO_PLAY_SETTING"), "Auto play");
        assert_eq!(friendly(""), "");
    }
}

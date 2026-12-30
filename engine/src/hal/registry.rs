//! Device discovery and selection: the paired headsets a backend can talk to, a stable
//! id for each that does not expose the Bluetooth address, and which one to connect to
//! when several are paired.

use super::models::{detect, Model};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vendor {
    Sony,
}

impl Vendor {
    pub fn code(self) -> &'static str {
        match self {
            Vendor::Sony => "sony",
        }
    }
}

/// A paired headset that a backend could control.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub address: u64,
    pub name: String,
    /// Windows reports the device as connected.
    pub connected: bool,
    pub vendor: Vendor,
    /// The model guessed from the Bluetooth name (the headset's own report wins once
    /// connected).
    pub model: Model,
    pub id: String,
}

/// A stable id for a device that does not reveal its Bluetooth address: the first 16 hex
/// digits of SHA-256 over a fixed prefix and the address. Kept in settings.json instead of
/// the address.
pub fn device_id(address: u64) -> String {
    let text = format!("soundstage-device:{:012X}", address & 0xFFFF_FFFF_FFFF);
    crate::dsp::sha256::hex(text.as_bytes())[..16].to_string()
}

/// The address with all but its last two bytes hidden, for display: "••:••:••:••:AB:CD".
pub fn short_address(address: u64) -> String {
    format!(
        "••:••:••:••:{:02X}:{:02X}",
        (address >> 8) & 0xFF,
        address & 0xFF
    )
}

/// The paired devices a backend exists for, connected ones first (stable otherwise).
pub fn candidates(paired: &[crate::bt::PairedDevice]) -> Vec<Candidate> {
    let mut list: Vec<Candidate> = paired
        .iter()
        .filter(|d| d.looks_like_sony())
        .map(|d| Candidate {
            address: d.address,
            name: d.name.clone(),
            connected: d.connected,
            vendor: Vendor::Sony,
            model: detect(&d.name),
            id: device_id(d.address),
        })
        .collect();
    list.sort_by_key(|c| !c.connected);
    list
}

/// The name of a connected audio device no backend exists for: Windows plays to it, but
/// Soundstage cannot read or change its settings.
pub fn audio_only(paired: &[crate::bt::PairedDevice]) -> Option<String> {
    paired
        .iter()
        .find(|d| d.connected && d.is_audio() && !d.looks_like_sony())
        .map(|d| d.name.clone())
}

/// Which device to control.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    /// The first connected candidate (the behaviour before device selection existed).
    Auto,
    /// Only this device (by `device_id`).
    Device(String),
}

impl Selection {
    pub fn from_setting(value: Option<&str>) -> Selection {
        match value {
            None | Some("") | Some("auto") => Selection::Auto,
            Some(id) => Selection::Device(id.to_string()),
        }
    }
    pub fn to_setting(&self) -> Option<String> {
        match self {
            Selection::Auto => None,
            Selection::Device(id) => Some(id.clone()),
        }
    }
    pub fn code(&self) -> &str {
        match self {
            Selection::Auto => "auto",
            Selection::Device(id) => id,
        }
    }
}

/// The candidate to connect to, or why there is none. `audio_only` is a connected device
/// from `audio_only`, if any.
pub fn choose<'a>(
    list: &'a [Candidate],
    selection: &Selection,
    audio_only: Option<&str>,
) -> Result<&'a Candidate, String> {
    match selection {
        Selection::Auto => list.iter().find(|c| c.connected).ok_or_else(|| match audio_only {
            Some(name) => format!("{} is connected for sound. Its own controls and head tracking are not available: Soundstage only knows Sony's.", name),
            None => "No headphones connected. Connect them in Windows Bluetooth settings.".to_string(),
        }),
        Selection::Device(id) => match list.iter().find(|c| &c.id == id) {
            Some(c) if c.connected => Ok(c),
            Some(c) => Err(format!("{} is not connected. Connect it in Windows Bluetooth settings, or choose Automatic on the Devices page.", c.name)),
            None => Err("The chosen headphones are no longer paired with this PC. Choose another device on the Devices page.".to_string()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bt::PairedDevice;

    fn paired(address: u64, name: &str, connected: bool) -> PairedDevice {
        PairedDevice {
            address,
            name: name.into(),
            connected,
            class: 0x240404, // a wearable headset
        }
    }

    #[test]
    fn ids_are_stable_and_hide_the_address() {
        let a = device_id(0x0011_2233_4455);
        assert_eq!(a.len(), 16);
        assert_eq!(a, device_id(0x0011_2233_4455));
        assert_ne!(a, device_id(0x0011_2233_4456));
        assert!(!a.to_uppercase().contains("112233"));
        // Bits above 48 are not part of a Bluetooth address.
        assert_eq!(device_id(0xFF00_0011_2233_4455), a);
        assert_eq!(short_address(0x0011_2233_ABCD), "••:••:••:••:AB:CD");
    }

    #[test]
    fn only_sony_devices_are_candidates_and_connected_come_first() {
        let list = candidates(&[
            paired(1, "Keyboard", true),
            paired(2, "WH-1000XM5", false),
            paired(3, "WH-1000XM6", true),
            paired(4, "WF-1000XM5", false),
        ]);
        let names: Vec<&str> = list.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["WH-1000XM6", "WH-1000XM5", "WF-1000XM5"]);
        assert_eq!(list[0].model, Model::Wh1000Xm6);
        assert_eq!(list[1].model, Model::Wh1000Xm5);
        assert_eq!(list[0].id, device_id(3));
    }

    #[test]
    fn renamed_and_le_names_are_still_sony() {
        for name in ["Sam's WH-1000XM6", "LE_WH-1000XM6", "LE_WF-1000XM5"] {
            let list = [paired(1, name, true)];
            assert_eq!(candidates(&list).len(), 1, "{name}");
            assert_eq!(audio_only(&list), None, "{name}");
        }
    }

    #[test]
    fn selection_picks_the_right_device() {
        let list = candidates(&[
            paired(2, "WH-1000XM5", true),
            paired(3, "WH-1000XM6", true),
            paired(4, "WH-1000XM4", false),
        ]);
        assert_eq!(choose(&list, &Selection::Auto, None).unwrap().address, 2);
        assert_eq!(
            choose(&list, &Selection::Device(device_id(3)), None)
                .unwrap()
                .address,
            3
        );
        let e = choose(&list, &Selection::Device(device_id(4)), Some("Buds")).unwrap_err();
        assert!(e.contains("WH-1000XM4 is not connected"));
        assert!(choose(&list, &Selection::Device("0000".into()), None)
            .unwrap_err()
            .contains("no longer paired"));
        assert_eq!(
            choose(&[], &Selection::Auto, None).unwrap_err(),
            "No headphones connected. Connect them in Windows Bluetooth settings."
        );
        assert_eq!(
            choose(&list[2..], &Selection::Auto, Some("Galaxy Buds3 Pro")).unwrap_err(),
            "Galaxy Buds3 Pro is connected for sound. Its own controls and head tracking are not available: Soundstage only knows Sony's."
        );
    }

    #[test]
    fn audio_only_is_a_connected_audio_device_that_is_not_sony() {
        let keyboard = PairedDevice {
            class: 0x002540,
            ..paired(1, "Keyboard", true)
        };
        let mut list = vec![
            keyboard,
            paired(2, "WH-1000XM5", true),
            paired(3, "JBL Go 4", false),
        ];
        assert_eq!(audio_only(&list), None);
        list.push(paired(4, "Galaxy Buds3 Pro", true));
        assert_eq!(audio_only(&list).as_deref(), Some("Galaxy Buds3 Pro"));
    }

    #[test]
    fn selection_round_trips_through_settings() {
        assert_eq!(Selection::from_setting(None), Selection::Auto);
        assert_eq!(Selection::from_setting(Some("auto")), Selection::Auto);
        let s = Selection::from_setting(Some("abc"));
        assert_eq!(s, Selection::Device("abc".into()));
        assert_eq!(s.to_setting().as_deref(), Some("abc"));
        assert_eq!(Selection::Auto.to_setting(), None);
        assert_eq!(s.code(), "abc");
    }
}

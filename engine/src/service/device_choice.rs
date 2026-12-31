//! Picks the output and the capture device from the devices Windows lists. Plain logic with
//! no Windows calls, so it is unit-tested on any platform; app.rs applies the result.

use crate::wasapi::{DeviceInfo, DeviceKind};

/// What the choice depends on besides the device list.
#[derive(Clone, Copy, Debug, Default)]
pub struct Choice<'a> {
    pub saved_output: Option<&'a str>,
    /// The output the user picked in this run of the engine.
    pub picked_output: Option<&'a str>,
    pub current_output: Option<&'a str>,
    /// The saved capture device, else the current one.
    pub source: Option<&'a str>,
}

impl DeviceKind {
    pub fn worn(self) -> bool {
        matches!(self, DeviceKind::Headphones | DeviceKind::Headset)
    }
}

/// The ids in `found` that were not in `before`. None when `before` is empty: that is the
/// first look, not a device being connected.
pub fn just_appeared<'a>(before: &[DeviceInfo], found: &'a [DeviceInfo]) -> Vec<&'a str> {
    if before.is_empty() {
        return Vec::new();
    }
    found
        .iter()
        .filter(|d| !before.iter().any(|b| b.id == d.id))
        .map(|d| d.id.as_str())
        .collect()
}

/// The output and the capture device to use; never the same one. Headphones win over saved
/// speakers unless the user picked an output in this run (docs/protocol.md).
pub fn choose(
    found: &[DeviceInfo],
    appeared: &[&str],
    c: Choice,
) -> (Option<DeviceInfo>, Option<DeviceInfo>) {
    let by_id = |id: Option<&str>| found.iter().find(|d| Some(d.id.as_str()) == id);
    // What may be picked without the user asking for it.
    let automatic = |d: &&DeviceInfo| {
        d.kind != DeviceKind::Virtual
            && Some(d.id.as_str()) != c.source
            && !d.name.to_lowercase().contains("hands-free")
    };
    let worn = |kind: DeviceKind| {
        found
            .iter()
            .filter(|d| d.kind == kind)
            .filter(automatic)
            .min_by_key(|d| {
                // Staying on the current one keeps two headphones from taking turns.
                if appeared.contains(&d.id.as_str()) {
                    0
                } else if Some(d.id.as_str()) == c.current_output {
                    1
                } else {
                    2
                }
            })
    };
    let by_name = |needle: &str| {
        found
            .iter()
            .filter(automatic)
            .find(|d| d.name.to_lowercase().contains(needle))
    };
    let saved = by_id(c.saved_output);
    let output = if saved.is_some_and(|d| d.kind.worn()) {
        saved
    } else {
        let picked = by_id(c.picked_output).is_some();
        (!picked)
            .then(|| worn(DeviceKind::Headphones).or_else(|| worn(DeviceKind::Headset)))
            .flatten()
            .or(saved)
            .or_else(|| by_id(c.current_output))
            .or_else(|| by_name("wh-1000x"))
            .or_else(|| by_name("wf-1000x"))
    };
    let free = |d: &&DeviceInfo| Some(&d.id) != output.map(|o| &o.id);
    let capture = |needle: &str| {
        found
            .iter()
            .filter(free)
            .find(|d| d.name.to_lowercase().contains(needle))
    };
    let source = by_id(c.source)
        .filter(free)
        .or_else(|| capture("steam streaming speakers"))
        .or_else(|| capture("virtual audio driver"))
        .or_else(|| by_id(Some("phone"))); // phone::SOURCE_ID
    (output.cloned(), source.cloned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(id: &str, name: &str, kind: DeviceKind) -> DeviceInfo {
        DeviceInfo {
            id: id.into(),
            name: name.into(),
            kind,
            ..Default::default()
        }
    }
    fn speakers() -> DeviceInfo {
        dev("spk", "Speakers (Realtek(R) Audio)", DeviceKind::Speakers)
    }
    fn steam() -> DeviceInfo {
        dev(
            "steam",
            "Speakers (Steam Streaming Speakers)",
            DeviceKind::Virtual,
        )
    }
    fn buds() -> DeviceInfo {
        dev(
            "buds",
            "Headphones (Galaxy Buds3 Pro)",
            DeviceKind::Headphones,
        )
    }
    fn zduo() -> DeviceInfo {
        dev("zduo", "Headphones (Z-DUO 2)", DeviceKind::Headphones)
    }
    fn saved_speakers() -> Choice<'static> {
        Choice {
            saved_output: Some("spk"),
            current_output: Some("spk"),
            source: Some("steam"),
            ..Default::default()
        }
    }
    fn ids(found: &[DeviceInfo], appeared: &[&str], c: Choice) -> (String, String) {
        let (o, s) = choose(found, appeared, c);
        let id = |d: Option<DeviceInfo>| d.map(|d| d.id).unwrap_or_default();
        (id(o), id(s))
    }
    fn output(found: &[DeviceInfo], appeared: &[&str], c: Choice) -> String {
        ids(found, appeared, c).0
    }

    #[test]
    fn connected_headphones_win_over_saved_speakers_and_losing_them_goes_back() {
        let (alone, both) = ([speakers(), steam()], [speakers(), steam(), buds()]);
        let appeared = just_appeared(&alone, &both);
        assert_eq!(appeared, ["buds"]);
        assert_eq!(
            ids(&both, &appeared, saved_speakers()),
            ("buds".into(), "steam".into())
        );
        // Also when they were connected before the engine started.
        assert!(just_appeared(&[], &both).is_empty());
        assert_eq!(output(&both, &[], saved_speakers()), "buds");
        let on_buds = Choice {
            current_output: Some("buds"),
            ..saved_speakers()
        };
        assert_eq!(output(&alone, &[], on_buds), "spk");
    }

    #[test]
    fn an_output_picked_in_this_run_is_kept_while_present() {
        let c = Choice {
            picked_output: Some("spk"),
            ..saved_speakers()
        };
        assert_eq!(output(&[speakers(), buds()], &["buds"], c), "spk");
        assert_eq!(output(&[buds()], &[], c), "buds");
    }

    #[test]
    fn saved_headphones_win_over_newly_connected_ones() {
        let c = Choice {
            saved_output: Some("buds"),
            current_output: Some("buds"),
            ..saved_speakers()
        };
        assert_eq!(output(&[zduo(), buds()], &["zduo"], c), "buds");
        // Saved but absent: the others stand in, then the saved ones take over again.
        assert_eq!(output(&[speakers(), zduo()], &[], c), "zduo");
        // Nothing to wear: loudspeakers nobody chose stay silent.
        assert_eq!(output(&[speakers(), steam()], &[], c), "");
    }

    #[test]
    fn the_newest_headphones_win_and_then_stay() {
        let found = [speakers(), buds(), zduo()];
        let on = |id| Choice {
            current_output: Some(id),
            ..saved_speakers()
        };
        assert_eq!(output(&found, &["zduo"], on("buds")), "zduo");
        assert_eq!(output(&found, &[], on("zduo")), "zduo");
    }

    #[test]
    fn virtual_and_hands_free_devices_are_never_picked_automatically() {
        let handsfree = dev(
            "hf",
            "Headset (WH-1000XM5 Hands-Free AG Audio)",
            DeviceKind::Headset,
        );
        let headset = dev("hs", "Headset (USB)", DeviceKind::Headset);
        let found = [speakers(), steam(), handsfree.clone()];
        assert_eq!(output(&found, &["hf", "steam"], saved_speakers()), "spk");
        assert_eq!(output(&found[2..], &["hf"], saved_speakers()), "");
        let found = [speakers(), handsfree, headset.clone()];
        assert_eq!(output(&found, &["hf"], saved_speakers()), "hs");
        // Headphones come before a headset.
        assert_eq!(output(&[headset, buds()], &[], saved_speakers()), "buds");
    }

    #[test]
    fn the_source_is_never_the_output() {
        let capture_buds = Choice {
            source: Some("buds"),
            ..saved_speakers()
        };
        assert_eq!(
            ids(&[speakers(), steam(), buds()], &["buds"], capture_buds),
            ("spk".into(), "buds".into())
        );
        let onto_steam = Choice {
            saved_output: Some("steam"),
            ..saved_speakers()
        };
        assert_eq!(
            ids(&[steam()], &[], onto_steam),
            ("steam".into(), String::new())
        );
    }

    #[test]
    fn sony_names_are_still_found_without_a_device_type() {
        let sony = dev("xm5", "WH-1000XM5", DeviceKind::Other);
        assert_eq!(output(&[sony], &[], Choice::default()), "xm5");
    }
}

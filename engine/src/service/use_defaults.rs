//! "Use Soundstage defaults": one switch that plays the sound a fresh install has, while
//! every choice the user made stays stored untouched and comes back exactly when the
//! switch goes off. settings.json key "UseDefaults" (docs/configuration.md).
//!
//! While it is on, the sound settings in effect are the defaults (`defaults`):
//! - ear model: measured ear responses on, the built-in ear profile (`hrtf_set::BUILT_IN`);
//! - room: the "Classic" built-in room at 15 %, no impulse response, match direct on;
//! - Soundstage processing: a fresh chain (on, Soundstage EQ off and flat, no stereo tools
//!   or dynamics, the safety limiter);
//! - headphone correction: none.
//!
//! What it never touches: devices, head tracking, speaker layout, delay, the mixer, app
//! behaviour, and the headphones' own settings (their EQ and noise control live in the
//! headphones, so they are not Soundstage's to overlay).
//!
//! Nothing here writes the user's settings: app.rs asks `effective` for what to play, and
//! commands that change a setting keep changing the stored value. The key is not part of
//! a profile (profiles.rs `EXCLUDED`), so applying a profile, by hand or by automatic
//! switching, changes the stored settings underneath and never switches the defaults off.

use super::settings::AppSettings;
use crate::dsp::fx::ProcessingConfig;
use crate::dsp::room::RoomConfig;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

/// The format of the "UseDefaults" object this engine writes.
pub const CONFIG_VERSION: u32 = 1;
/// Longest ear profile id kept as the previous choice.
const MAX_ID_CHARS: usize = 128;

/// settings.json "UseDefaults".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct UseDefaultsConfig {
    /// Format of this object (`CONFIG_VERSION`); a newer number is kept, never lowered.
    pub version: u32,
    /// Play the defaults instead of the user's sound settings.
    pub enabled: bool,
    /// The ear profile the user had before choosing the default one by hand, so the app
    /// can offer "Back to <name>". Cleared when they choose any other profile.
    pub previous_ear_profile: Option<String>,
    /// Fields a newer Soundstage added, kept so saving never drops them.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for UseDefaultsConfig {
    fn default() -> Self {
        UseDefaultsConfig {
            version: CONFIG_VERSION,
            enabled: false,
            previous_ear_profile: None,
            extra: Map::new(),
        }
    }
}

/// An ear profile id as profile ids are made: letters, digits, '.', '_' and '-'.
fn plausible_id(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= MAX_ID_CHARS
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

impl UseDefaultsConfig {
    /// Repairs a hand-edited object: a zero version, and a previous profile that is not
    /// an id. Returns true if anything changed.
    pub fn sanitize(&mut self) -> bool {
        let before = self.clone();
        if self.version == 0 {
            self.version = CONFIG_VERSION;
        }
        if self
            .previous_ear_profile
            .as_deref()
            .is_some_and(|id| !plausible_id(id))
        {
            self.previous_ear_profile = None;
        }
        *self != before
    }

    /// Records a hand choice of ear profile: choosing the default one remembers what was
    /// chosen before (for "Back to <name>"), choosing any other forgets it.
    pub fn note_ear_choice(&mut self, before: &str, chosen: &str) {
        if chosen == default_ear_profile() {
            if before != chosen && plausible_id(before) {
                self.previous_ear_profile = Some(before.to_string());
            }
        } else {
            self.previous_ear_profile = None;
        }
    }
}

/// The default ear profile (the built-in KEMAR set, the default since 0.2).
pub fn default_ear_profile() -> &'static str {
    crate::dsp::hrtf_set::BUILT_IN
}

/// The sound settings that play.
#[derive(Clone, Debug, PartialEq)]
pub struct Sound {
    pub measured_model: bool,
    pub ear_profile: String,
    pub room_percent: f64,
    pub match_direct: bool,
    pub processing: ProcessingConfig,
    pub room: RoomConfig,
    /// Whether the headphone correction may apply (it still needs an imported, switched-on
    /// correction for the model in use).
    pub correction: bool,
}

/// The defaults: what a fresh install plays.
pub fn defaults() -> Sound {
    let fresh = AppSettings::default();
    Sound {
        measured_model: fresh.measured_model,
        ear_profile: default_ear_profile().to_string(),
        room_percent: fresh.room_percent,
        match_direct: fresh.match_direct,
        processing: ProcessingConfig::default(),
        room: RoomConfig::default(),
        correction: false,
    }
}

/// The user's own sound settings, as stored.
pub fn stored(s: &AppSettings) -> Sound {
    Sound {
        measured_model: s.measured_model,
        ear_profile: s.ear_profile.clone(),
        room_percent: s.room_percent,
        match_direct: s.match_direct,
        processing: s.processing.clone(),
        room: s.room.clone(),
        correction: true,
    }
}

/// The sound settings in effect: the defaults while the switch is on, else the user's.
pub fn effective(s: &AppSettings) -> Sound {
    if s.use_defaults.enabled {
        defaults()
    } else {
        stored(s)
    }
}

/// What the switch covers, for the app to list (the classic engine reports fewer).
pub const COVERS: &[&str] = &[
    "earProfile",
    "measuredModel",
    "room",
    "matchDirect",
    "processing",
    "headphoneCorrection",
];

/// The `useDefaults` field of the `state` event and the `defaults.*` replies.
pub fn state_json(s: &AppSettings) -> Value {
    let list = crate::dsp::hrtf_set::profiles();
    state_view(s, |id| {
        list.iter().find(|p| p.id == id).map(|p| p.name.clone())
    })
}

/// `state_json` with the ear profile names from `name` (None: not installed).
fn state_view(s: &AppSettings, name: impl Fn(&str) -> Option<String>) -> Value {
    let e = effective(s);
    let previous = s
        .use_defaults
        .previous_ear_profile
        .as_deref()
        .filter(|id| *id != s.ear_profile && name(id).is_some());
    json!({
        "enabled": s.use_defaults.enabled,
        "covers": COVERS,
        "defaultEarProfile": default_ear_profile(),
        "defaultEarProfileName": name(default_ear_profile()),
        "previousEarProfile": previous,
        "previousEarProfileName": previous.and_then(name),
        "effective": {
            "measuredModel": e.measured_model,
            "earProfile": e.ear_profile,
            "roomPercent": e.room_percent,
            "matchDirect": e.match_direct,
            "processing": if s.use_defaults.enabled { "defaults" } else { "yours" },
            "headphoneCorrection": e.correction,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::fx::biquad::FilterKind;
    use crate::dsp::fx::eq::EqBand;

    /// Settings far from the defaults in every covered value.
    fn tuned() -> AppSettings {
        let mut s = AppSettings {
            measured_model: false,
            ear_profile: "sadie-h3".into(),
            room_percent: 42.0,
            match_direct: false,
            ..Default::default()
        };
        s.processing.eq.enabled = true;
        s.processing.eq.bands = vec![EqBand::new(FilterKind::Peaking, 1000.0, 3.0, 1.0)];
        s.processing.width_percent = 140.0;
        s.room.apply_preset("Living room").unwrap();
        s.room.ir_path = Some("C:\\rooms\\hall.wav".into());
        s.room.ir_enabled = true;
        s
    }

    #[test]
    fn off_plays_the_users_settings() {
        let s = tuned();
        assert_eq!(effective(&s), stored(&s));
        assert_eq!(effective(&s).ear_profile, "sadie-h3");
        assert!(effective(&s).correction);
    }

    #[test]
    fn on_plays_the_defaults_and_keeps_the_stored_settings() {
        let mut s = tuned();
        let before = serde_json::to_value(&s).unwrap();
        s.use_defaults.enabled = true;
        let e = effective(&s);
        assert_eq!(e, defaults());
        assert_eq!(e.ear_profile, crate::dsp::hrtf_set::BUILT_IN);
        assert!(e.measured_model && e.match_direct && !e.correction);
        assert_eq!(e.room_percent, 15.0);
        assert_eq!(e.processing, ProcessingConfig::default());
        assert_eq!(e.room, RoomConfig::default());
        // the stored settings are what they were, apart from the switch itself
        let mut now = serde_json::to_value(&s).unwrap();
        now["UseDefaults"]["Enabled"] = json!(false);
        assert_eq!(now, before);
    }

    #[test]
    fn switching_off_restores_exactly() {
        let mut s = tuned();
        let mine = stored(&s);
        for _ in 0..3 {
            s.use_defaults.enabled = true;
            assert_eq!(effective(&s), defaults());
            s.use_defaults.enabled = false;
            assert_eq!(effective(&s), mine);
        }
        // and through a save and load
        let dir = std::env::temp_dir().join(format!("ss-defaults-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        s.use_defaults.enabled = true;
        std::fs::write(&path, serde_json::to_string(&s).unwrap()).unwrap();
        let (mut back, outcome) = AppSettings::load_from(&path);
        assert!(outcome.issue.is_none());
        assert!(back.use_defaults.enabled);
        assert_eq!(effective(&back), defaults());
        back.use_defaults.enabled = false;
        assert_eq!(effective(&back), mine);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edits_while_on_are_kept_for_later() {
        let mut s = tuned();
        s.use_defaults.enabled = true;
        s.room_percent = 70.0;
        s.processing.width_percent = 60.0;
        assert_eq!(
            effective(&s),
            defaults(),
            "edits do not play while the defaults are on"
        );
        s.use_defaults.enabled = false;
        let e = effective(&s);
        assert_eq!((e.room_percent, e.processing.width_percent), (70.0, 60.0));
    }

    #[test]
    fn profiles_and_automatic_switching_leave_the_switch_alone() {
        use super::super::profiles;
        let mut s = tuned();
        s.use_defaults.enabled = true;
        let snap = profiles::snapshot(&s);
        assert!(!snap.contains_key("UseDefaults"), "not saved in a profile");
        // applying a profile (what automatic switching does too) changes the stored
        // settings underneath and keeps the defaults playing
        let mut map = Map::new();
        map.insert("RoomPercent".into(), json!(5));
        map.insert("EarProfile".into(), json!("sadie-d2"));
        map.insert(
            "UseDefaults".into(),
            json!({ "Version": 1, "Enabled": false }),
        );
        let next = profiles::merged(&s, &map).unwrap();
        assert!(
            next.use_defaults.enabled,
            "a profile file carrying the key does not switch it off"
        );
        assert_eq!(
            (next.room_percent, next.ear_profile.as_str()),
            (5.0, "sadie-d2")
        );
        assert_eq!(effective(&next), defaults());
        let mut off = next.clone();
        off.use_defaults.enabled = false;
        assert_eq!(effective(&off).ear_profile, "sadie-d2");
    }

    #[test]
    fn the_key_round_trips_and_keeps_unknown_fields() {
        let text =
            r#"{"Version": 3, "Enabled": true, "PreviousEarProfile": "viking-t", "Later": [1, 2]}"#;
        let mut c: UseDefaultsConfig = serde_json::from_str(text).unwrap();
        assert!(!c.sanitize());
        assert_eq!(c.version, 3, "a newer version is never lowered");
        let back = serde_json::to_value(&c).unwrap();
        assert_eq!(back, serde_json::from_str::<Value>(text).unwrap());
        // a missing key and an empty object are the defaults
        assert_eq!(
            serde_json::from_str::<UseDefaultsConfig>("{}").unwrap(),
            UseDefaultsConfig::default()
        );
        let mut bad: UseDefaultsConfig =
            serde_json::from_str(r#"{"Version": 0, "PreviousEarProfile": "..\\x y"}"#).unwrap();
        assert!(bad.sanitize());
        assert_eq!(
            (bad.version, bad.previous_ear_profile),
            (CONFIG_VERSION, None)
        );
    }

    #[test]
    fn choosing_the_default_ear_profile_remembers_the_previous_one() {
        let mut c = UseDefaultsConfig::default();
        let d = default_ear_profile();
        c.note_ear_choice("sadie-d2", d);
        assert_eq!(c.previous_ear_profile.as_deref(), Some("sadie-d2"));
        c.note_ear_choice(d, d);
        assert_eq!(
            c.previous_ear_profile.as_deref(),
            Some("sadie-d2"),
            "choosing it again keeps the way back"
        );
        c.note_ear_choice(d, "viking-t");
        assert_eq!(c.previous_ear_profile, None, "another choice forgets it");
    }

    #[test]
    fn state_names_the_way_back_and_what_plays() {
        let mut s = tuned();
        s.use_defaults
            .note_ear_choice(&s.ear_profile.clone(), default_ear_profile());
        s.ear_profile = default_ear_profile().into();
        let names = |id: &str| {
            ["mit-kemar", "sadie-h3"]
                .contains(&id)
                .then(|| format!("Name of {}", id))
        };
        let v = state_view(&s, names);
        assert_eq!(v["enabled"], false);
        assert_eq!(v["previousEarProfile"], "sadie-h3");
        assert_eq!(v["previousEarProfileName"], "Name of sadie-h3");
        assert_eq!(v["defaultEarProfileName"], "Name of mit-kemar");
        assert_eq!(v["effective"]["processing"], "yours");
        s.use_defaults.enabled = true;
        let v = state_view(&s, names);
        assert_eq!(v["effective"]["earProfile"], default_ear_profile());
        assert_eq!(v["effective"]["headphoneCorrection"], false);
        assert_eq!(v["covers"].as_array().unwrap().len(), COVERS.len());
        // a previous profile that no longer exists is not offered
        s.use_defaults.previous_ear_profile = Some("gone-profile".into());
        assert!(state_view(&s, names)["previousEarProfile"].is_null());
        // the real list always has the built-in profile
        assert!(state_json(&s)["defaultEarProfileName"].as_str().is_some());
    }
}

//! Settings kept between runs, in %AppData%\Soundstage\settings.json: the same file and
//! format as the C# engine, so either engine reads what the other saved.
//!
//! The file carries "SchemaVersion" (2 now; a file without it is version 1). Loading a
//! version 1 file backs it up once as settings.v1.bak.json and migrates it; keys this
//! engine does not know (written by the classic engine or a newer version) are kept and
//! written back unchanged. A file that cannot be read is copied aside as
//! settings.corrupt-<time>.json before defaults are used, and the problem is reported to
//! the app. docs/configuration.md describes every key.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The settings format this engine writes.
pub const SCHEMA_VERSION: u32 = 2;

fn yes() -> bool {
    true
}
fn d_prediction() -> f64 {
    100.0
}
fn d_room() -> f64 {
    15.0
}
fn d_profile() -> String {
    crate::dsp::hrtf_set::BUILT_IN.to_string()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AppSettings {
    /// Format version of the file; see the module notes.
    pub schema_version: u32,
    /// The profile last applied (see profiles.rs), if any.
    pub active_profile: Option<String>,
    /// Keys this engine does not know, kept so saving never drops them.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
    pub output_id: Option<String>,
    pub source_id: Option<String>,
    #[serde(default = "yes")]
    pub tracking: bool,
    #[serde(default = "yes")]
    pub auto_center: bool,
    #[serde(default = "d_prediction")]
    pub prediction_ms: f64,
    #[serde(default = "yes")]
    pub measured_model: bool,
    /// Which measured ear responses to use; see `dsp::hrtf_set::profiles`.
    #[serde(default = "d_profile")]
    pub ear_profile: String,
    #[serde(default = "d_room")]
    pub room_percent: f64,
    /// Correct the spatial mix's tone and level to match plain playback.
    #[serde(default = "yes")]
    pub match_direct: bool,
    /// Point Windows at the capture device while spatial audio is on, and back afterwards.
    #[serde(default = "yes")]
    pub auto_switch_output: bool,
    #[serde(default = "yes")]
    pub close_to_tray: bool,
    #[serde(default = "yes")]
    pub hotkeys: bool,
    /// The user left spatial audio on; resume it when the app or headphones come back.
    pub spatial_on: bool,
    /// What Windows was playing to before Soundstage redirected it.
    pub previous_output_id: Option<String>,
    /// 0 lowest delay, 1 balanced, 2 safest.
    pub latency: i32,
    /// Check GitHub for a newer release at startup.
    #[serde(default = "yes")]
    pub check_for_updates: bool,
    /// Which engine the app starts: 0 this Rust engine, 1 the classic C# engine.
    pub engine: i32,
    /// Soundstage's own processing chain (Soundstage EQ, dynamics, effects); see dsp/fx.
    #[serde(default)]
    pub processing: crate::dsp::fx::ProcessingConfig,
    /// The room acoustics stage; preset "Classic" keeps the built-in room (RoomPercent).
    #[serde(default)]
    pub room: crate::dsp::room::RoomConfig,
    /// Speaker layout and distance model (see dsp/layouts.rs). Only this engine reads it.
    #[serde(default)]
    pub spatial: crate::dsp::layouts::SpatialConfig,
    /// Head tracking preferences beyond the keys above (see tracker/config.rs).
    #[serde(default)]
    pub tracking_config: crate::tracker::config::TrackingConfig,
    /// Head movement as the camera in games (see gameview.rs). Never part of a profile.
    #[serde(default)]
    pub game_view: crate::gameview::GameViewConfig,
    /// Advanced buffer overrides on top of `latency` (see `ring::BufferConfig`).
    #[serde(default)]
    pub buffering: crate::ring::BufferConfig,
    /// Headphone device selection, battery alerts and per-device presets (see hal/presets.rs).
    #[serde(default)]
    pub devices: crate::hal::presets::DevicesConfig,
    /// Per-app mixer: groups, rules, per-app choices (see mixer/config.rs).
    #[serde(default)]
    pub mixer: crate::mixer::config::MixerConfig,
    /// Automatic profile switching: rules "while this app plays, use that profile" (see
    /// auto_profiles.rs). App behaviour, so never part of a profile.
    #[serde(default)]
    pub auto_profiles: super::auto_profiles::AutoProfilesConfig,
    /// Headphone correction: imported corrections per headphone model and which model is
    /// in use (see hp_correction.rs). Belongs to the headphones, so never part of a profile.
    #[serde(default)]
    pub headphone_correction: super::hp_correction::HeadphoneCorrectionConfig,
    /// "Use Soundstage defaults": play the default sound settings while keeping the user's
    /// own (see use_defaults.rs). App behaviour, so never part of a profile.
    #[serde(default)]
    pub use_defaults: super::use_defaults::UseDefaultsConfig,
}

impl Default for AppSettings {
    fn default() -> Self {
        AppSettings {
            schema_version: SCHEMA_VERSION,
            active_profile: None,
            extra: Map::new(),
            output_id: None,
            source_id: None,
            tracking: true,
            auto_center: true,
            prediction_ms: 100.0,
            measured_model: true,
            ear_profile: d_profile(),
            room_percent: 15.0,
            match_direct: true,
            auto_switch_output: true,
            close_to_tray: true,
            hotkeys: true,
            spatial_on: false,
            previous_output_id: None,
            latency: 0,
            check_for_updates: true,
            engine: 0,
            processing: Default::default(),
            room: Default::default(),
            spatial: Default::default(),
            tracking_config: Default::default(),
            game_view: Default::default(),
            buffering: crate::ring::BufferConfig::default(),
            devices: Default::default(),
            mixer: Default::default(),
            auto_profiles: Default::default(),
            headphone_correction: Default::default(),
            use_defaults: Default::default(),
        }
    }
}

pub fn file_path() -> Option<PathBuf> {
    #[cfg(not(desktop))]
    if let Some(dir) = crate::phone::data_dir() {
        return Some(dir.join("settings.json"));
    }
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("Soundstage").join("settings.json"))
}

/// The problem found when the settings were last loaded, for the app to show once.
static LOAD_ISSUE: Mutex<Option<String>> = Mutex::new(None);

/// The message about an unreadable settings file, if loading found one; taken once.
pub fn take_load_issue() -> Option<String> {
    LOAD_ISSUE.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// What loading a settings file found.
#[derive(Debug, Default)]
pub struct LoadOutcome {
    /// The file was migrated (or repaired) and should be saved in the current format.
    pub changed: bool,
    /// A message for the user when the file could not be read as it was.
    pub issue: Option<String>,
    /// Where the unreadable original was copied, if it was.
    pub corrupt_copy: Option<PathBuf>,
}

/// "20261219-084200" for a Unix time, in UTC.
pub fn utc_stamp(unix_secs: u64) -> String {
    let days = (unix_secs / 86400) as i64;
    let rem = unix_secs % 86400;
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        y,
        m,
        d,
        rem / 3600,
        (rem / 60) % 60,
        rem % 60
    )
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Copies an unreadable settings file aside, never overwriting an earlier copy.
fn keep_corrupt_copy(path: &Path) -> Option<PathBuf> {
    let dir = path.parent()?;
    let stamp = utc_stamp(now_secs());
    for n in 0..100 {
        let name = if n == 0 {
            format!("settings.corrupt-{}.json", stamp)
        } else {
            format!("settings.corrupt-{}-{}.json", stamp, n)
        };
        let target = dir.join(name);
        if target.exists() {
            continue;
        }
        return match std::fs::copy(path, &target) {
            Ok(_) => Some(target),
            Err(e) => {
                super::protocol::log(&format!(
                    "could not keep a copy of the unreadable settings: {}",
                    e
                ));
                None
            }
        };
    }
    None
}

/// Version 1 (no "SchemaVersion" key) to version 2. Version 2 only adds keys, so every
/// existing value carries over unchanged.
fn migrate_v1_to_v2(obj: &mut Map<String, Value>) {
    obj.insert("SchemaVersion".into(), Value::from(2));
}

/// Builds settings from a JSON object, keeping every key whose value fits. Returns the
/// settings and the keys that had to be reset to their defaults.
fn salvage(obj: &Map<String, Value>) -> (AppSettings, Vec<String>) {
    let mut good = match serde_json::to_value(AppSettings::default()) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    let mut reset = Vec::new();
    for (key, value) in obj {
        let mut trial = good.clone();
        trial.insert(key.clone(), value.clone());
        if serde_json::from_value::<AppSettings>(Value::Object(trial.clone())).is_ok() {
            good = trial;
        } else {
            reset.push(key.clone());
        }
    }
    let settings = serde_json::from_value(Value::Object(good)).unwrap_or_default();
    (settings, reset)
}

impl AppSettings {
    /// Loads the settings, migrating and saving them in the current format if needed. A
    /// problem is logged, sent to the app as an `error` event and kept for `take_load_issue`.
    pub fn load() -> AppSettings {
        let Some(path) = file_path() else {
            return AppSettings::default();
        };
        let (settings, outcome) = AppSettings::load_from(&path);
        if let Some(issue) = &outcome.issue {
            super::protocol::log(&format!("settings: {}", issue));
            super::protocol::record_error("settings_unreadable", issue);
            super::protocol::emit(
                "error",
                serde_json::json!({ "code": "settings_unreadable", "message": issue }),
            );
            *LOAD_ISSUE.lock().unwrap_or_else(|e| e.into_inner()) = Some(issue.clone());
        }
        if outcome.changed {
            settings.save();
        }
        settings
    }

    /// Loads the settings at `path`. Never fails: a missing file gives defaults, and an
    /// unreadable one gives defaults (or the keys that could be saved) plus a copy of the
    /// original and a message.
    pub fn load_from(path: &Path) -> (AppSettings, LoadOutcome) {
        let mut outcome = LoadOutcome::default();
        let text = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return (AppSettings::default(), outcome)
            }
            Err(e) => {
                outcome.issue = Some(format!("Your settings file could not be opened ({}), so Soundstage is using default settings.", e));
                return (AppSettings::default(), outcome);
            }
        };
        let parsed = std::str::from_utf8(&text)
            .map_err(|e| e.to_string())
            .and_then(|t| {
                serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}'))
                    .map_err(|e| e.to_string())
            });
        let mut obj = match parsed {
            Ok(Value::Object(obj)) => obj,
            other => {
                let why = match other {
                    Err(e) => e,
                    Ok(_) => "it is not a JSON object".into(),
                };
                outcome.corrupt_copy = keep_corrupt_copy(path);
                outcome.issue = Some(Self::corrupt_message(&why, outcome.corrupt_copy.as_deref()));
                outcome.changed = true;
                return (AppSettings::default(), outcome);
            }
        };

        let version = match obj.get("SchemaVersion") {
            None | Some(Value::Null) => 1,
            Some(v) => v
                .as_u64()
                .filter(|v| *v >= 1)
                .map(|v| v.min(u32::MAX as u64) as u32)
                .unwrap_or(1),
        };
        if version < 2 {
            let backup = path.with_file_name("settings.v1.bak.json");
            if !backup.exists() {
                if let Err(e) = std::fs::copy(path, &backup) {
                    super::protocol::log(&format!(
                        "could not back up the version 1 settings: {}",
                        e
                    ));
                }
            }
            migrate_v1_to_v2(&mut obj);
            outcome.changed = true;
        } else if version > SCHEMA_VERSION {
            // A newer Soundstage wrote this. Read what this version knows, keep the rest,
            // and keep the newer version number so nothing is migrated twice.
            super::protocol::log(&format!(
                "settings are from a newer version (format {}); unknown keys are kept",
                version
            ));
        }

        match serde_json::from_value::<AppSettings>(Value::Object(obj.clone())) {
            Ok(mut s) => {
                s.schema_version = version.max(SCHEMA_VERSION);
                (s, outcome)
            }
            Err(e) => {
                let (mut s, reset) = salvage(&obj);
                s.schema_version = version.max(SCHEMA_VERSION);
                outcome.corrupt_copy = keep_corrupt_copy(path);
                let detail = if reset.is_empty() {
                    e.to_string()
                } else {
                    format!(
                        "these settings had invalid values and were reset: {}",
                        reset.join(", ")
                    )
                };
                outcome.issue = Some(Self::corrupt_message(
                    &detail,
                    outcome.corrupt_copy.as_deref(),
                ));
                outcome.changed = true;
                (s, outcome)
            }
        }
    }

    fn corrupt_message(why: &str, copy: Option<&Path>) -> String {
        match copy.and_then(|c| c.file_name()) {
            Some(name) => format!(
                "Your settings file could not be read ({}). Soundstage started with default values for what it could not read, and kept the original as {}.",
                why,
                name.to_string_lossy()
            ),
            None => format!("Your settings file could not be read ({}). Soundstage started with default values for what it could not read.", why),
        }
    }

    /// Writes the settings atomically. Only the command thread calls this, and each write
    /// uses its own temporary file, so two saves never overwrite each other's half-written
    /// file.
    pub fn save(&self) {
        let Some(path) = file_path() else { return };
        if let Err(e) = self.save_to(&path) {
            super::protocol::log(&format!("could not save settings: {}", e));
        }
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        super::validate::write_atomic(path, &json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::validate::tests::temp_dir;
    use serde_json::json;

    fn write(path: &Path, v: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, v).unwrap();
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    /// A settings file as version 0.5.0 of either engine wrote it.
    const V1: &str = r#"{
  "OutputId": "{0.0.0.00000000}.{hp}",
  "SourceId": "{0.0.0.00000000}.{cable}",
  "Tracking": false,
  "AutoCenter": true,
  "PredictionMs": 80,
  "MeasuredModel": true,
  "EarProfile": "sadie-h5",
  "RoomPercent": 35,
  "MatchDirect": false,
  "AutoSwitchOutput": true,
  "CloseToTray": false,
  "Hotkeys": true,
  "SpatialOn": true,
  "PreviousOutputId": null,
  "Latency": 1,
  "CheckForUpdates": false,
  "Engine": 1,
  "ClassicOnlyThing": { "Nested": [1, 2, 3] }
}"#;

    #[test]
    fn missing_file_gives_defaults_without_a_problem() {
        let dir = temp_dir("settings-missing");
        let (s, o) = AppSettings::load_from(&dir.join("settings.json"));
        assert_eq!(s.schema_version, SCHEMA_VERSION);
        assert!(s.tracking);
        assert!(o.issue.is_none() && !o.changed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn version_1_migrates_without_losing_anything() {
        let dir = temp_dir("settings-v1");
        let path = dir.join("settings.json");
        write(&path, V1);
        let (s, o) = AppSettings::load_from(&path);
        assert!(o.changed && o.issue.is_none());
        assert_eq!(s.schema_version, 2);
        assert!(!s.tracking);
        assert_eq!(s.prediction_ms, 80.0);
        assert_eq!(s.ear_profile, "sadie-h5");
        assert_eq!(s.room_percent, 35.0);
        assert_eq!(s.latency, 1);
        assert_eq!(s.engine, 1);
        assert!(s.spatial_on && !s.close_to_tray && !s.check_for_updates);
        assert_eq!(s.output_id.as_deref(), Some("{0.0.0.00000000}.{hp}"));
        assert_eq!(
            s.extra.get("ClassicOnlyThing"),
            Some(&json!({ "Nested": [1, 2, 3] }))
        );

        // The original is backed up byte for byte.
        assert_eq!(
            std::fs::read_to_string(dir.join("settings.v1.bak.json")).unwrap(),
            V1
        );

        // Saving writes the version and every key back, unknown ones included.
        s.save_to(&path).unwrap();
        let saved = read_json(&path);
        assert_eq!(saved["SchemaVersion"], json!(2));
        assert_eq!(saved["ClassicOnlyThing"], json!({ "Nested": [1, 2, 3] }));
        assert_eq!(saved["EarProfile"], json!("sadie-h5"));
        assert_eq!(saved["ActiveProfile"], Value::Null);
        let original: Value = serde_json::from_str(V1).unwrap();
        for (k, v) in original.as_object().unwrap() {
            // Numbers compare by value: 80 and 80.0 are the same setting.
            match (v.as_f64(), saved[k].as_f64()) {
                (Some(a), Some(b)) => assert_eq!(a, b, "key {} changed", k),
                _ => assert_eq!(&saved[k], v, "key {} changed", k),
            }
        }

        // Loading the saved file again needs no migration.
        let (again, o2) = AppSettings::load_from(&path);
        assert!(!o2.changed && o2.issue.is_none());
        assert_eq!(again.extra, s.extra);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_version_1_backup_is_made_only_once() {
        let dir = temp_dir("settings-backup");
        let path = dir.join("settings.json");
        write(&path, V1);
        AppSettings::load_from(&path);
        write(&path, "{\"RoomPercent\": 99}");
        AppSettings::load_from(&path);
        assert_eq!(
            std::fs::read_to_string(dir.join("settings.v1.bak.json")).unwrap(),
            V1
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unreadable_json_is_kept_aside_and_reported() {
        let dir = temp_dir("settings-corrupt");
        let path = dir.join("settings.json");
        write(&path, "{\"Tracking\": tru");
        let (s, o) = AppSettings::load_from(&path);
        assert!(s.tracking);
        assert_eq!(s.schema_version, SCHEMA_VERSION);
        let copy = o.corrupt_copy.clone().expect("a copy of the bad file");
        assert!(copy
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("settings.corrupt-"));
        assert_eq!(
            std::fs::read_to_string(&copy).unwrap(),
            "{\"Tracking\": tru"
        );
        assert!(o.issue.unwrap().contains("settings.corrupt-"));
        assert!(o.changed);

        // A second bad file the same second gets its own copy.
        let (_, o2) = AppSettings::load_from(&path);
        assert_ne!(o2.corrupt_copy.unwrap(), copy);

        write(&path, "[1, 2]");
        let (_, o3) = AppSettings::load_from(&path);
        assert!(o3.issue.unwrap().contains("not a JSON object"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn values_of_the_wrong_type_are_reset_and_the_rest_kept() {
        let dir = temp_dir("settings-salvage");
        let path = dir.join("settings.json");
        write(&path, "{\"SchemaVersion\": 2, \"Tracking\": \"yes\", \"RoomPercent\": 40, \"Latency\": \"x\", \"Mystery\": 5}");
        let (s, o) = AppSettings::load_from(&path);
        assert!(s.tracking);
        assert_eq!(s.room_percent, 40.0);
        assert_eq!(s.latency, 0);
        assert_eq!(s.extra.get("Mystery"), Some(&json!(5)));
        let issue = o.issue.unwrap();
        assert!(
            issue.contains("Tracking") && issue.contains("Latency"),
            "{}",
            issue
        );
        assert!(o.corrupt_copy.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_newer_format_is_never_downgraded() {
        let dir = temp_dir("settings-newer");
        let path = dir.join("settings.json");
        write(
            &path,
            "{\"SchemaVersion\": 7, \"RoomPercent\": 20, \"Future\": {\"X\": true}}",
        );
        let (s, o) = AppSettings::load_from(&path);
        assert!(!o.changed && o.issue.is_none());
        assert_eq!(s.schema_version, 7);
        s.save_to(&path).unwrap();
        let saved = read_json(&path);
        assert_eq!(saved["SchemaVersion"], json!(7));
        assert_eq!(saved["Future"], json!({"X": true}));
        assert!(!dir.join("settings.v1.bak.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn automatic_profile_rules_round_trip() {
        let dir = temp_dir("settings-auto");
        let path = dir.join("settings.json");
        // A file from before the key existed gets the defaults: off, no rules.
        write(&path, V1);
        let (s, _) = AppSettings::load_from(&path);
        assert!(!s.auto_profiles.enabled && s.auto_profiles.rules.is_empty());
        s.save_to(&path).unwrap();
        assert_eq!(
            read_json(&path)["AutoProfiles"],
            json!({ "Version": 1, "Enabled": false, "Rules": [], "RevertTo": null })
        );

        let text = r#"{"SchemaVersion": 2, "AutoProfiles": {"Version": 1, "Enabled": true,
            "Rules": [{"App": "game.exe", "Profile": "Gaming"}, {"App": "discord.exe", "Profile": "Communication"}],
            "RevertTo": "General", "Later": [1]}}"#;
        write(&path, text);
        let (s, o) = AppSettings::load_from(&path);
        assert!(o.issue.is_none() && !o.changed);
        let a = &s.auto_profiles;
        assert!(a.enabled);
        assert_eq!(a.rules.len(), 2);
        assert_eq!(
            a.rules[1].profile, "Communication",
            "order is priority and is kept"
        );
        assert_eq!(a.revert_to.as_deref(), Some("General"));
        s.save_to(&path).unwrap();
        let saved = read_json(&path);
        let original: Value = serde_json::from_str(text).unwrap();
        assert_eq!(
            saved["AutoProfiles"], original["AutoProfiles"],
            "saved exactly as read, unknown fields included"
        );

        // A value of the wrong type resets only this key.
        write(&path, "{\"SchemaVersion\": 2, \"RoomPercent\": 33, \"AutoProfiles\": {\"Rules\": \"game.exe\"}}");
        let (s, o) = AppSettings::load_from(&path);
        assert_eq!(s.room_percent, 33.0);
        assert!(s.auto_profiles.rules.is_empty());
        assert!(o.issue.unwrap().contains("AutoProfiles"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn headphone_correction_round_trips() {
        let dir = temp_dir("settings-hpc");
        let path = dir.join("settings.json");
        // A file from before the key existed gets the defaults: follow the headphones, nothing imported.
        write(&path, V1);
        let (s, _) = AppSettings::load_from(&path);
        assert_eq!(s.headphone_correction.model, "auto");
        assert!(s.headphone_correction.models.is_empty());
        s.save_to(&path).unwrap();
        assert_eq!(
            read_json(&path)["HeadphoneCorrection"],
            json!({ "Version": 1, "Model": "auto", "Models": {} })
        );

        let text = r#"{"SchemaVersion": 2, "HeadphoneCorrection": {"Version": 1, "Model": "WH-1000XM5", "Later": true,
            "Models": {"WH-1000XM5": {"Enabled": true, "Name": "Sony WH-1000XM5 ParametricEQ", "Format": "ParametricEQ",
              "Source": "my own download", "MeasuredMode": "nc", "PreampDb": -6.4,
              "Filters": [{"Kind": "LowShelf", "Freq": 105.0, "GainDb": 5.5, "Q": 0.7}, {"Kind": "Peaking", "Freq": 2234.0, "GainDb": -3.8, "Q": 1.41}],
              "Points": [], "ImportedAt": 1766400000, "Future": [1]}}}}"#;
        write(&path, text);
        let (s, o) = AppSettings::load_from(&path);
        assert!(o.issue.is_none() && !o.changed);
        let h = &s.headphone_correction;
        assert_eq!(h.model, "WH-1000XM5");
        let c = &h.models["WH-1000XM5"];
        assert_eq!(
            c.measured_mode,
            crate::dsp::fx::correction::MeasuredMode::NoiseCancelling
        );
        assert_eq!(c.filters.len(), 2);
        assert!(c.validate().is_ok());
        s.save_to(&path).unwrap();
        let saved = read_json(&path);
        let original: Value = serde_json::from_str(text).unwrap();
        assert_eq!(
            saved["HeadphoneCorrection"], original["HeadphoneCorrection"],
            "saved exactly as read, unknown fields included"
        );

        // A value of the wrong type resets only this key.
        write(&path, "{\"SchemaVersion\": 2, \"RoomPercent\": 31, \"HeadphoneCorrection\": {\"Models\": [1, 2]}}");
        let (s, o) = AppSettings::load_from(&path);
        assert_eq!(s.room_percent, 31.0);
        assert!(s.headphone_correction.models.is_empty());
        assert!(o.issue.unwrap().contains("HeadphoneCorrection"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn use_defaults_round_trips() {
        let dir = temp_dir("settings-defaults");
        let path = dir.join("settings.json");
        // A file from before the key existed: the switch is off, nothing else changes.
        write(&path, V1);
        let (s, _) = AppSettings::load_from(&path);
        assert!(!s.use_defaults.enabled);
        assert_eq!(s.use_defaults.previous_ear_profile, None);
        s.save_to(&path).unwrap();
        assert_eq!(
            read_json(&path)["UseDefaults"],
            json!({ "Version": 1, "Enabled": false, "PreviousEarProfile": null })
        );

        let text = r#"{"SchemaVersion": 2, "EarProfile": "sadie-h5", "UseDefaults": {"Version": 1, "Enabled": true, "PreviousEarProfile": "sadie-d2", "Later": {"x": 1}}}"#;
        write(&path, text);
        let (s, o) = AppSettings::load_from(&path);
        assert!(o.issue.is_none() && !o.changed);
        assert!(s.use_defaults.enabled);
        assert_eq!(
            s.ear_profile, "sadie-h5",
            "the user's ear profile stays stored"
        );
        s.save_to(&path).unwrap();
        let original: Value = serde_json::from_str(text).unwrap();
        assert_eq!(
            read_json(&path)["UseDefaults"],
            original["UseDefaults"],
            "saved exactly as read, unknown fields included"
        );

        // A value of the wrong type resets only this key.
        write(
            &path,
            "{\"SchemaVersion\": 2, \"RoomPercent\": 27, \"UseDefaults\": {\"Enabled\": \"yes\"}}",
        );
        let (s, o) = AppSettings::load_from(&path);
        assert_eq!(s.room_percent, 27.0);
        assert!(!s.use_defaults.enabled);
        assert!(o.issue.unwrap().contains("UseDefaults"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_byte_order_mark_is_accepted() {
        let dir = temp_dir("settings-bom");
        let path = dir.join("settings.json");
        write(&path, "\u{feff}{\"SchemaVersion\": 2, \"RoomPercent\": 22}");
        let (s, o) = AppSettings::load_from(&path);
        assert!(o.issue.is_none());
        assert_eq!(s.room_percent, 22.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn utc_stamps() {
        assert_eq!(utc_stamp(0), "19700101-000000");
        assert_eq!(utc_stamp(951_782_400), "20000229-000000");
        assert_eq!(utc_stamp(1_797_669_720), "20261219-084200");
    }
}

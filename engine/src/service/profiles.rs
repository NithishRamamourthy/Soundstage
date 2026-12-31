//! Named configuration profiles: snapshots of the sound settings kept as files in
//! %AppData%\Soundstage\profiles\<name>.json, so a setup for games, music or calls can be
//! saved and brought back in one step.
//!
//! A profile holds every settings.json key except the ones that belong to the app or to
//! the moment (see `EXCLUDED`), stored as plain JSON. Settings added later, nested objects
//! included, are therefore part of new profiles without any change here. Applying a profile
//! merges its keys over the current settings; app.rs then puts them into effect through
//! the same paths as the individual setting commands.
//!
//! File format (docs/configuration.md):
//! {"Kind": "SoundstageProfile", "SchemaVersion": 2, "Name": "Gaming", "Settings": {...}}
//!
//! Automatic switching (a profile while an app plays) is in auto_profiles.rs; its rules
//! ("AutoProfiles") are app behaviour, so they are never part of a profile.

use super::protocol::{CmdError, Code};
use super::settings::{AppSettings, SCHEMA_VERSION};
use super::validate;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

pub const PROFILE_KIND: &str = "SoundstageProfile";
/// Largest profile file accepted for import or read.
pub const MAX_PROFILE_BYTES: u64 = 256 * 1024;
/// Most profiles kept, so the folder listing stays small.
pub const MAX_PROFILES: usize = 200;
/// Most settings keys in one profile.
const MAX_KEYS: usize = 256;

/// settings.json keys that are never part of a profile: the file's own bookkeeping, window
/// and app behaviour, what belongs to the headphones (devices, headphone correction), what
/// Soundstage is doing right now, the game view, and the "Use Soundstage defaults" switch (so a profile,
/// applied by hand or automatically, never switches the defaults off behind the user's
/// back; it changes their stored settings, which play once the switch is off).
pub const EXCLUDED: &[&str] = &[
    "SchemaVersion",
    "ActiveProfile",
    "CloseToTray",
    "Hotkeys",
    "CheckForUpdates",
    "PreviousOutputId",
    "SpatialOn",
    "Devices",
    "AutoProfiles",
    "HeadphoneCorrection",
    "UseDefaults",
    "GameView",
];

/// The settings keys that take effect without restarting audio. Anything else a profile
/// changes restarts a running session so the engine picks it up.
pub const LIVE_KEYS: &[&str] = &[
    "RoomPercent",
    "MatchDirect",
    "Tracking",
    "AutoCenter",
    "PredictionMs",
    "AutoSwitchOutput",
    "Engine",
    "ActiveProfile",
    "TrackingConfig",
    "Processing",
    "Room",
    "Spatial",
    "Mixer",
    "AutoProfiles",
];

/// The starting profiles written the first time the profiles folder is created. They are
/// starting points for the user's own tuning, not measured optimums: each sets only the
/// delay mode, room amount and head tracking options, and leaves devices and the ear
/// profile alone.
pub fn built_ins() -> Vec<(&'static str, Value)> {
    vec![
        // Lowest delay and a dry room for clear positions.
        (
            "Gaming",
            json!({ "Latency": 0, "RoomPercent": 10, "Tracking": true, "AutoCenter": true, "PredictionMs": 100, "MatchDirect": true }),
        ),
        // The fewest dropouts and a little more room.
        (
            "Music",
            json!({ "Latency": 2, "RoomPercent": 25, "Tracking": true, "AutoCenter": true, "PredictionMs": 100, "MatchDirect": true }),
        ),
        // A balanced queue and the most room.
        (
            "Movies",
            json!({ "Latency": 1, "RoomPercent": 30, "Tracking": true, "AutoCenter": true, "PredictionMs": 100, "MatchDirect": true }),
        ),
        // Low delay, no room, voices fixed in front.
        (
            "Communication",
            json!({ "Latency": 0, "RoomPercent": 0, "Tracking": false, "AutoCenter": true, "PredictionMs": 100, "MatchDirect": true }),
        ),
        // Soundstage's defaults.
        (
            "General",
            json!({ "Latency": 0, "RoomPercent": 15, "Tracking": true, "AutoCenter": true, "PredictionMs": 100, "MatchDirect": true }),
        ),
    ]
}

/// Removes the keys a profile must never carry, and the saved EQ presets inside
/// `Processing`: those are the user's library, not part of one setup.
pub fn sanitize(map: &mut Map<String, Value>) {
    for k in EXCLUDED {
        map.remove(*k);
    }
    if let Some(Value::Object(processing)) = map.get_mut("Processing") {
        processing.remove("UserPresets");
    }
}

/// The profile-relevant part of the current settings.
pub fn snapshot(settings: &AppSettings) -> Map<String, Value> {
    let mut map = match serde_json::to_value(settings) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    sanitize(&mut map);
    map
}

/// The current settings with a profile's keys laid over them. Fails if a value has the
/// wrong type. App-only keys in the profile are ignored, and the saved EQ presets stay as
/// they are now.
pub fn merged(
    current: &AppSettings,
    profile: &Map<String, Value>,
) -> Result<AppSettings, CmdError> {
    let mut base = match serde_json::to_value(current) {
        Ok(Value::Object(m)) => m,
        _ => {
            return Err(CmdError::new(
                Code::Internal,
                "The current settings could not be read.",
            ))
        }
    };
    let mut overlay = profile.clone();
    sanitize(&mut overlay);
    for (k, v) in overlay {
        base.insert(k, v);
    }
    let mut next: AppSettings = serde_json::from_value(Value::Object(base)).map_err(|e| {
        CmdError::invalid(format!(
            "The profile has a setting of the wrong type: {}",
            e
        ))
    })?;
    next.schema_version = current.schema_version;
    next.active_profile = current.active_profile.clone();
    next.processing.user_presets = current.processing.user_presets.clone();
    Ok(next)
}

/// The top-level keys whose values differ between two settings snapshots.
pub fn changed_keys(a: &AppSettings, b: &AppSettings) -> Vec<String> {
    let (Ok(Value::Object(a)), Ok(Value::Object(b))) =
        (serde_json::to_value(a), serde_json::to_value(b))
    else {
        return Vec::new();
    };
    let mut keys: Vec<String> = a
        .keys()
        .chain(b.keys())
        .filter(|k| a.get(*k) != b.get(*k))
        .cloned()
        .collect();
    keys.sort();
    keys.dedup();
    keys
}

/// The JSON text of a profile file.
pub fn to_file_text(name: &str, settings: &Map<String, Value>) -> String {
    let doc = json!({ "Kind": PROFILE_KIND, "SchemaVersion": SCHEMA_VERSION, "Name": name, "Settings": settings });
    serde_json::to_string_pretty(&doc).unwrap_or_default()
}

/// Reads and checks a profile file's text: size and nesting limits, the kind marker, a
/// format version this engine understands, a settings object whose values fit. Returns
/// the name it carries (if any) and its settings, with app-only keys removed.
pub fn parse_file_text(text: &str) -> Result<(Option<String>, Map<String, Value>), CmdError> {
    if text.len() as u64 > MAX_PROFILE_BYTES {
        return Err(CmdError::invalid("The profile file is too large."));
    }
    if validate::json_depth(text) > super::protocol::MAX_DEPTH {
        return Err(CmdError::invalid("The profile file nests too deeply."));
    }
    let not_profile = || CmdError::invalid("That file is not a Soundstage profile.");
    let doc: Value = serde_json::from_str(text).map_err(|_| not_profile())?;
    let obj = doc.as_object().ok_or_else(not_profile)?;
    if obj.get("Kind").and_then(Value::as_str) != Some(PROFILE_KIND) {
        return Err(not_profile());
    }
    let version = obj
        .get("SchemaVersion")
        .and_then(Value::as_u64)
        .ok_or_else(|| CmdError::invalid("The profile has no format version."))?;
    if version > SCHEMA_VERSION as u64 {
        return Err(CmdError::new(
            Code::Unsupported,
            "The profile was made by a newer version of Soundstage. Update Soundstage to use it.",
        ));
    }
    if version < 2 {
        return Err(CmdError::invalid(
            "The profile's format version is not valid.",
        ));
    }
    let mut settings = obj
        .get("Settings")
        .and_then(Value::as_object)
        .cloned()
        .ok_or_else(|| CmdError::invalid("The profile has no settings."))?;
    if settings.len() > MAX_KEYS {
        return Err(CmdError::invalid("The profile has too many settings."));
    }
    sanitize(&mut settings);
    // Every value must fit the settings it would replace.
    merged(&AppSettings::default(), &settings)?;
    let name = obj.get("Name").and_then(Value::as_str).map(str::to_string);
    Ok((name, settings))
}

fn io_err(what: &str, e: std::io::Error) -> CmdError {
    CmdError::new(Code::Io, format!("{}: {}", what, e))
}

fn name_arg(raw: &str) -> Result<String, CmdError> {
    validate::profile_name(raw).map_err(CmdError::invalid)
}

/// The profiles folder and the operations on it. Every name is validated before it
/// becomes part of a path, so a name can never point outside the folder.
pub struct Store {
    dir: PathBuf,
}

impl Store {
    /// The profiles folder next to settings.json, created with the starting profiles the
    /// first time.
    pub fn open_default() -> Result<Store, CmdError> {
        let no_folder = || CmdError::new(Code::Io, "There is no folder for Soundstage's settings.");
        let settings = super::settings::file_path().ok_or_else(no_folder)?;
        let dir = settings
            .parent()
            .map(|d| d.join("profiles"))
            .ok_or_else(no_folder)?;
        let store = Store::new(dir);
        store.ensure_seeded()?;
        Ok(store)
    }

    pub fn new(dir: PathBuf) -> Store {
        Store { dir }
    }

    /// Creates the folder with the starting profiles the first time. A folder that
    /// already exists is left as it is, so deleted starting profiles stay deleted.
    pub fn ensure_seeded(&self) -> Result<(), CmdError> {
        if self.dir.exists() {
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir)
            .map_err(|e| io_err("Could not create the profiles folder", e))?;
        for (name, settings) in built_ins() {
            let map = settings.as_object().cloned().unwrap_or_default();
            validate::write_atomic(&self.path_for(name), &to_file_text(name, &map))
                .map_err(|e| io_err("Could not write a starting profile", e))?;
        }
        Ok(())
    }

    fn path_for(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{}.json", name))
    }

    /// Profile names, sorted without regard to case.
    pub fn list(&self) -> Result<Vec<String>, CmdError> {
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_err("Could not read the profiles folder", e)),
        };
        let mut names = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file()
                || !path
                    .extension()
                    .map(|e| e.eq_ignore_ascii_case("json"))
                    .unwrap_or(false)
            {
                continue;
            }
            let Some(stem) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
                continue;
            };
            if validate::profile_name(&stem).as_deref() == Ok(stem.as_str()) {
                names.push(stem);
            }
        }
        names.sort_by_key(|n| n.to_lowercase());
        Ok(names)
    }

    /// The stored name matching `name` without regard to case (Windows file names are
    /// case-insensitive, so "gaming" and "Gaming" are one profile).
    pub fn find(&self, name: &str) -> Result<Option<String>, CmdError> {
        Ok(self
            .list()?
            .into_iter()
            .find(|n| n.to_lowercase() == name.to_lowercase()))
    }

    fn existing(&self, raw: &str) -> Result<String, CmdError> {
        let name = name_arg(raw)?;
        self.find(&name)?.ok_or_else(|| {
            CmdError::new(
                Code::NotFound,
                format!("There is no profile called \"{}\".", name),
            )
        })
    }

    /// Reads a stored profile's settings.
    pub fn read(&self, raw: &str) -> Result<(String, Map<String, Value>), CmdError> {
        let name = self.existing(raw)?;
        let text = validate::read_capped(&self.path_for(&name), MAX_PROFILE_BYTES)
            .map_err(|e| CmdError::new(Code::Io, e))?;
        let (_, settings) = parse_file_text(&text)?;
        Ok((name, settings))
    }

    fn write(&self, name: &str, settings: &Map<String, Value>) -> Result<(), CmdError> {
        let mut clean = settings.clone();
        sanitize(&mut clean);
        validate::write_atomic(&self.path_for(name), &to_file_text(name, &clean))
            .map_err(|e| io_err("Could not save the profile", e))
    }

    fn check_room(&self) -> Result<(), CmdError> {
        if self.list()?.len() >= MAX_PROFILES {
            return Err(CmdError::invalid(format!(
                "Soundstage keeps at most {} profiles; delete one first.",
                MAX_PROFILES
            )));
        }
        Ok(())
    }

    /// Makes a new profile; fails if one by that name exists.
    pub fn create(&self, raw: &str, settings: &Map<String, Value>) -> Result<String, CmdError> {
        let name = name_arg(raw)?;
        if let Some(existing) = self.find(&name)? {
            return Err(CmdError::new(
                Code::AlreadyExists,
                format!("A profile called \"{}\" already exists.", existing),
            ));
        }
        self.check_room()?;
        std::fs::create_dir_all(&self.dir)
            .map_err(|e| io_err("Could not create the profiles folder", e))?;
        self.write(&name, settings)?;
        Ok(name)
    }

    /// Saves settings under a name, replacing a profile of that name. Returns the stored
    /// name and whether it was new.
    pub fn save(
        &self,
        raw: &str,
        settings: &Map<String, Value>,
    ) -> Result<(String, bool), CmdError> {
        let name = name_arg(raw)?;
        match self.find(&name)? {
            Some(existing) => {
                self.write(&existing, settings)?;
                Ok((existing, false))
            }
            None => self.create(&name, settings).map(|n| (n, true)),
        }
    }

    pub fn delete(&self, raw: &str) -> Result<String, CmdError> {
        let name = self.existing(raw)?;
        std::fs::remove_file(self.path_for(&name))
            .map_err(|e| io_err("Could not delete the profile", e))?;
        Ok(name)
    }

    pub fn duplicate(&self, raw: &str, new_raw: &str) -> Result<String, CmdError> {
        let (_, settings) = self.read(raw)?;
        self.create(new_raw, &settings)
    }

    /// Renames a profile. A change of case only ("gaming" to "Gaming") is allowed.
    pub fn rename(&self, raw: &str, new_raw: &str) -> Result<(String, String), CmdError> {
        let (old, settings) = self.read(raw)?;
        let new = name_arg(new_raw)?;
        if let Some(existing) = self.find(&new)? {
            if existing != old {
                return Err(CmdError::new(
                    Code::AlreadyExists,
                    format!("A profile called \"{}\" already exists.", existing),
                ));
            }
        }
        if new == old {
            return Ok((old, new));
        }
        // Move the old file aside first (on Windows a change of case is the same file),
        // write the new one, and put the old one back if that fails.
        let temp = self.dir.join(format!(".rename-{}.tmp", std::process::id()));
        std::fs::rename(self.path_for(&old), &temp)
            .map_err(|e| io_err("Could not rename the profile", e))?;
        if let Err(e) = self.write(&new, &settings) {
            let _ = std::fs::rename(&temp, self.path_for(&old));
            return Err(e);
        }
        let _ = std::fs::remove_file(&temp);
        Ok((old, new))
    }

    /// Copies a profile file from elsewhere into the folder. The name comes from the
    /// `name` argument, else the name in the file, else the file's own name.
    pub fn import(
        &self,
        path: &str,
        name: Option<&str>,
        overwrite: bool,
    ) -> Result<String, CmdError> {
        let path = validate::user_json_path(path).map_err(CmdError::invalid)?;
        let text = validate::read_capped(&path, MAX_PROFILE_BYTES)
            .map_err(|e| CmdError::new(Code::Io, e))?;
        let (inner, settings) = parse_file_text(&text)?;
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned());
        let chosen = name
            .map(str::to_string)
            .or(inner)
            .or(stem)
            .unwrap_or_default();
        let name = name_arg(&chosen)?;
        match self.find(&name)? {
            Some(existing) if overwrite => {
                self.write(&existing, &settings)?;
                Ok(existing)
            }
            Some(existing) => Err(CmdError::new(
                Code::AlreadyExists,
                format!("A profile called \"{}\" already exists.", existing),
            )),
            None => self.create(&name, &settings),
        }
    }

    /// Writes a profile to a file the user chose. The folder must exist. An existing file
    /// is replaced only with `overwrite`, and only if it is itself a Soundstage profile, so
    /// an export can never clobber some other program's file.
    pub fn export(
        &self,
        raw: &str,
        path: &str,
        overwrite: bool,
    ) -> Result<(String, PathBuf), CmdError> {
        let (name, settings) = self.read(raw)?;
        let target = validate::user_json_path(path).map_err(CmdError::invalid)?;
        let folder_ok = target.parent().map(Path::is_dir).unwrap_or(false);
        if !folder_ok {
            return Err(CmdError::new(
                Code::NotFound,
                "The folder to export to does not exist.",
            ));
        }
        if target.exists() {
            if !overwrite {
                return Err(CmdError::new(
                    Code::AlreadyExists,
                    "A file with that name already exists.",
                ));
            }
            let theirs = validate::read_capped(&target, MAX_PROFILE_BYTES).ok();
            let kind = theirs
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .and_then(|v| v.get("Kind").cloned());
            if kind != Some(json!(PROFILE_KIND)) {
                return Err(CmdError::invalid("That file is not a Soundstage profile, so it was not replaced. Choose another name."));
            }
        }
        validate::write_atomic(&target, &to_file_text(&name, &settings))
            .map_err(|e| io_err("Could not export the profile", e))?;
        Ok((name, target))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::validate::tests::temp_dir;

    fn store(tag: &str) -> (Store, PathBuf) {
        let root = temp_dir(tag);
        let s = Store::new(root.join("profiles"));
        s.ensure_seeded().unwrap();
        (s, root)
    }

    #[test]
    fn starting_profiles_are_seeded_once() {
        let (s, root) = store("prof-seed");
        assert_eq!(
            s.list().unwrap(),
            vec!["Communication", "Gaming", "General", "Movies", "Music"]
        );
        for (name, _) in built_ins() {
            let (_, settings) = s.read(name).unwrap();
            assert!(settings.contains_key("Latency"));
            assert!(
                !settings.contains_key("OutputId"),
                "starting profiles leave devices alone"
            );
        }
        s.delete("Music").unwrap();
        s.ensure_seeded().unwrap();
        assert!(
            !s.list().unwrap().contains(&"Music".to_string()),
            "a deleted starting profile stays deleted"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn snapshots_leave_out_app_only_keys() {
        let mut settings = AppSettings::default();
        settings
            .extra
            .insert("FutureFeature".into(), json!({ "Width": 0.5 }));
        settings.active_profile = Some("Gaming".into());
        let snap = snapshot(&settings);
        for k in EXCLUDED {
            assert!(!snap.contains_key(*k), "{} must not be in a profile", k);
        }
        assert!(
            snap.contains_key("Latency")
                && snap.contains_key("OutputId")
                && snap.contains_key("EarProfile")
                && snap.contains_key("Engine")
        );
        assert_eq!(
            snap.get("FutureFeature"),
            Some(&json!({ "Width": 0.5 })),
            "new nested settings are included automatically"
        );
    }

    #[test]
    fn crud_round_trip() {
        let (s, root) = store("prof-crud");
        let mut current = AppSettings {
            room_percent: 42.0,
            ..Default::default()
        };
        let snap = snapshot(&current);

        assert_eq!(s.create("Late night", &snap).unwrap(), "Late night");
        assert_eq!(
            s.create("late NIGHT", &snap).unwrap_err().code,
            Code::AlreadyExists
        );
        assert_eq!(
            s.read("LATE night").unwrap().1.get("RoomPercent"),
            Some(&json!(42.0))
        );

        assert_eq!(s.duplicate("Late night", "Copy").unwrap(), "Copy");
        assert_eq!(
            s.duplicate("Missing", "Copy 2").unwrap_err().code,
            Code::NotFound
        );
        assert_eq!(
            s.duplicate("Late night", "Gaming").unwrap_err().code,
            Code::AlreadyExists
        );

        assert_eq!(
            s.rename("Copy", "Renamed").unwrap(),
            ("Copy".into(), "Renamed".into())
        );
        assert!(s.find("Copy").unwrap().is_none());
        assert_eq!(
            s.rename("Renamed", "Gaming").unwrap_err().code,
            Code::AlreadyExists
        );
        assert_eq!(s.rename("renamed", "RENAMED").unwrap().1, "RENAMED");
        assert_eq!(s.find("renamed").unwrap().as_deref(), Some("RENAMED"));

        current.room_percent = 5.0;
        assert_eq!(
            s.save("late night", &snapshot(&current)).unwrap(),
            ("Late night".into(), false)
        );
        assert_eq!(
            s.read("Late night").unwrap().1.get("RoomPercent"),
            Some(&json!(5.0))
        );
        assert_eq!(
            s.save("Fresh", &snapshot(&current)).unwrap(),
            ("Fresh".into(), true)
        );

        assert_eq!(s.delete("RENAMED").unwrap(), "RENAMED");
        assert_eq!(s.delete("RENAMED").unwrap_err().code, Code::NotFound);
        let leftovers: Vec<_> = std::fs::read_dir(root.join("profiles"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn names_cannot_escape_the_folder() {
        let (s, root) = store("prof-names");
        let snap = snapshot(&AppSettings::default());
        let long = "x".repeat(65);
        for bad in [
            "../evil",
            "..\\evil",
            "a/b",
            "CON",
            "",
            long.as_str(),
            "nul.json",
        ] {
            assert_eq!(
                s.create(bad, &snap).unwrap_err().code,
                Code::InvalidArgument,
                "{:?}",
                bad
            );
        }
        assert!(!root.join("evil.json").exists());
        assert_eq!(
            s.read("../settings").unwrap_err().code,
            Code::InvalidArgument
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stray_files_in_the_folder_are_not_profiles() {
        let (s, root) = store("prof-stray");
        std::fs::write(root.join("profiles").join("notes.txt"), "x").unwrap();
        std::fs::write(root.join("profiles").join("CON.json"), "{}").unwrap();
        std::fs::write(root.join("profiles").join("Broken.json"), "{oops").unwrap();
        let names = s.list().unwrap();
        assert!(!names.contains(&"notes".to_string()) && !names.contains(&"CON".to_string()));
        assert_eq!(s.read("Broken").unwrap_err().code, Code::InvalidArgument);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn import_and_export() {
        let (s, root) = store("prof-io");
        let out = root.join("shared.json");
        let out_str = out.to_string_lossy().into_owned();
        let (name, path) = s.export("Gaming", &out_str, false).unwrap();
        assert_eq!((name.as_str(), path.as_path()), ("Gaming", out.as_path()));
        assert_eq!(
            s.export("Gaming", &out_str, false).unwrap_err().code,
            Code::AlreadyExists
        );
        assert!(
            s.export("Gaming", &out_str, true).is_ok(),
            "a Soundstage profile may be replaced"
        );

        // Never replace somebody else's file.
        let foreign = root.join("other.json");
        std::fs::write(&foreign, "{\"some\":\"config\"}").unwrap();
        assert_eq!(
            s.export("Gaming", &foreign.to_string_lossy(), true)
                .unwrap_err()
                .code,
            Code::InvalidArgument
        );
        assert_eq!(
            std::fs::read_to_string(&foreign).unwrap(),
            "{\"some\":\"config\"}"
        );

        // Bad targets.
        assert_eq!(
            s.export("Gaming", "relative.json", false).unwrap_err().code,
            Code::InvalidArgument
        );
        assert_eq!(
            s.export("Gaming", &root.join("x.txt").to_string_lossy(), false)
                .unwrap_err()
                .code,
            Code::InvalidArgument
        );
        assert_eq!(
            s.export(
                "Gaming",
                &root.join("no-such-dir").join("x.json").to_string_lossy(),
                false
            )
            .unwrap_err()
            .code,
            Code::NotFound
        );

        // Importing under the name stored in the file collides with Gaming...
        assert_eq!(
            s.import(&out_str, None, false).unwrap_err().code,
            Code::AlreadyExists
        );
        // ...so give it another name, or replace.
        assert_eq!(
            s.import(&out_str, Some("Gaming 2"), false).unwrap(),
            "Gaming 2"
        );
        assert_eq!(s.import(&out_str, None, true).unwrap(), "Gaming");
        assert_eq!(s.read("Gaming 2").unwrap().1, s.read("Gaming").unwrap().1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn imports_are_validated() {
        let (s, root) = store("prof-validate");
        let write = |name: &str, text: &str| {
            let p = root.join(name);
            std::fs::write(&p, text).unwrap();
            p.to_string_lossy().into_owned()
        };
        let code = |path: &str| s.import(path, Some("X"), false).unwrap_err().code;
        assert_eq!(
            code(&write("a.json", "{\"Latency\": 1}")),
            Code::InvalidArgument,
            "missing kind"
        );
        assert_eq!(code(&write("b.json", "not json")), Code::InvalidArgument);
        assert_eq!(
            code(&write(
                "c.json",
                "{\"Kind\":\"SoundstageProfile\",\"SchemaVersion\":99,\"Settings\":{}}"
            )),
            Code::Unsupported
        );
        assert_eq!(
            code(&write(
                "d.json",
                "{\"Kind\":\"SoundstageProfile\",\"Settings\":{}}"
            )),
            Code::InvalidArgument,
            "no version"
        );
        assert_eq!(code(&write("e.json", "{\"Kind\":\"SoundstageProfile\",\"SchemaVersion\":2,\"Settings\":{\"Latency\":\"fast\"}}")), Code::InvalidArgument, "wrong type");
        assert_eq!(
            code(&write(
                "f.json",
                "{\"Kind\":\"SoundstageProfile\",\"SchemaVersion\":2}"
            )),
            Code::InvalidArgument,
            "no settings"
        );
        let deep = format!(
            "{{\"Kind\":\"SoundstageProfile\",\"SchemaVersion\":2,\"Settings\":{{\"X\":{}{}}}}}",
            "[".repeat(40),
            "]".repeat(40)
        );
        assert_eq!(
            code(&write("g.json", &deep)),
            Code::InvalidArgument,
            "too deep"
        );
        let big = format!(
            "{{\"Kind\":\"SoundstageProfile\",\"SchemaVersion\":2,\"Settings\":{{\"X\":\"{}\"}}}}",
            "y".repeat(MAX_PROFILE_BYTES as usize)
        );
        assert_eq!(code(&write("h.json", &big)), Code::Io, "too large");
        assert_eq!(code(&root.join("missing.json").to_string_lossy()), Code::Io);
        assert_eq!(code("relative.json"), Code::InvalidArgument);

        // The name inside a file is checked, and app-only keys in it are dropped.
        let p = write("ok.json", "{\"Kind\":\"SoundstageProfile\",\"SchemaVersion\":2,\"Name\":\"../../evil\",\"Settings\":{\"Latency\":2,\"CloseToTray\":false,\"SpatialOn\":true}}");
        assert_eq!(
            s.import(&p, None, false).unwrap_err().code,
            Code::InvalidArgument
        );
        assert_eq!(s.import(&p, Some("Imported"), false).unwrap(), "Imported");
        let (_, settings) = s.read("Imported").unwrap();
        assert_eq!(settings.get("Latency"), Some(&json!(2)));
        assert!(!settings.contains_key("CloseToTray") && !settings.contains_key("SpatialOn"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn applying_a_profile_keeps_saved_eq_presets() {
        let preset = |name: &str| crate::dsp::fx::eq::EqPreset {
            name: name.into(),
            ..Default::default()
        };
        let mut current = AppSettings::default();
        current.processing.user_presets = vec![preset("Before")];
        let mut profile = snapshot(&current);
        assert!(
            profile["Processing"].get("UserPresets").is_none(),
            "presets are not part of a profile"
        );
        current.processing.user_presets.push(preset("After"));
        current.processing.width_percent = 150.0;
        let names = |s: &AppSettings| {
            s.processing
                .user_presets
                .iter()
                .map(|p| p.name.clone())
                .collect::<Vec<_>>()
        };
        let next = merged(&current, &profile).unwrap();
        assert_eq!(names(&next), ["Before", "After"]);
        assert_eq!(
            next.processing.width_percent, 100.0,
            "the rest of the processing comes from the profile"
        );
        // A profile file written by an earlier version still carries a list.
        profile["Processing"]["UserPresets"] = json!([]);
        assert_eq!(
            names(&merged(&current, &profile).unwrap()),
            ["Before", "After"]
        );
    }

    #[test]
    fn merging_keeps_app_keys_and_reports_changes() {
        let mut current = AppSettings {
            close_to_tray: false,
            active_profile: Some("Old".into()),
            ..Default::default()
        };
        let profile = json!({ "Latency": 2, "RoomPercent": 30, "CloseToTray": true, "FutureFeature": { "Width": 1 } });
        let next = merged(&current, profile.as_object().unwrap()).unwrap();
        assert_eq!(next.latency, 2);
        assert_eq!(next.room_percent, 30.0);
        assert!(
            !next.close_to_tray,
            "app-only keys never come from a profile"
        );
        assert_eq!(next.active_profile.as_deref(), Some("Old"));
        assert_eq!(
            next.extra.get("FutureFeature"),
            Some(&json!({ "Width": 1 }))
        );
        assert_eq!(
            changed_keys(&current, &next),
            vec!["FutureFeature", "Latency", "RoomPercent"]
        );
        let bad = json!({ "Latency": "x" });
        assert_eq!(
            merged(&current, bad.as_object().unwrap()).unwrap_err().code,
            Code::InvalidArgument
        );
        // Automatic switching rules belong to the app: a profile never brings or changes them.
        current.auto_profiles.enabled = true;
        let sneaky = json!({ "AutoProfiles": { "Enabled": false, "Rules": [{ "App": "x.exe", "Profile": "Y" }] } });
        let next = merged(&current, sneaky.as_object().unwrap()).unwrap();
        assert_eq!(next.auto_profiles, current.auto_profiles);
        assert!(!snapshot(&current).contains_key("AutoProfiles"));
    }
}

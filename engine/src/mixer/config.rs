//! The mixer's saved settings, kept in settings.json under "Mixer": app groups with their
//! default position and level, rules that put executables into groups, per-app choices,
//! and the session mutes a solo made, so they can be undone after a crash.
//!
//! Groups and rules are the user's own: the defaults below are starting points (common
//! executable names sorted into Communication, Music and Browser), not measurements.
//! Nothing here holds a Windows session volume: Windows keeps those itself.

use crate::dsp::layouts::{
    MAX_DISTANCE, MAX_GAIN_DB, MIN_DISTANCE, MIN_GAIN_DB, REFERENCE_DISTANCE,
};
use serde::{Deserialize, Serialize};

pub const MAX_GROUPS: usize = 32;
pub const MAX_RULES: usize = 256;
pub const MAX_APPS: usize = 256;
/// Most session mutes remembered for undoing a solo.
pub const MAX_RESTORE: usize = 128;
pub const MAX_NAME_CHARS: usize = 40;
pub const MAX_EXE_CHARS: usize = 128;
/// Widest spread between a stereo app's two virtual speakers, in degrees.
pub const MAX_WIDTH: f64 = 180.0;
pub const DEFAULT_WIDTH: f64 = 60.0;

/// A named group of apps with the position and level its apps get when they are
/// spatialised separately.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct GroupConfig {
    pub name: String,
    /// Degrees, positive to the right, -180 to 180.
    pub azimuth: f64,
    /// Degrees, positive up, -90 to 90.
    pub elevation: f64,
    /// Metres from the listener.
    pub distance: f64,
    /// Level of the separately spatialised source in Soundstage's mix.
    pub gain_db: f64,
    /// Degrees between a stereo app's left and right virtual speakers (0 puts both at
    /// the group's position).
    pub width: f64,
    /// Spatialise apps of this group separately as soon as their audio session appears.
    pub spatialise: bool,
}

impl Default for GroupConfig {
    fn default() -> Self {
        GroupConfig {
            name: String::new(),
            azimuth: 0.0,
            elevation: 0.0,
            distance: REFERENCE_DISTANCE,
            gain_db: 0.0,
            width: DEFAULT_WIDTH,
            spatialise: false,
        }
    }
}

/// Puts every app whose executable has this name into a group.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
pub struct RuleConfig {
    /// Executable name, such as "discord.exe" (matched without regard to case, with or
    /// without ".exe").
    pub exe: String,
    pub group: String,
}

/// The user's choices for one app (by executable name). Unset values come from the
/// app's group.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
pub struct AppConfig {
    pub exe: String,
    /// A group chosen for this app, overriding the rules.
    pub group: Option<String>,
    pub spatialise: Option<bool>,
    pub azimuth: Option<f64>,
    pub elevation: Option<f64>,
    pub distance: Option<f64>,
    pub gain_db: Option<f64>,
    pub width: Option<f64>,
    /// Silences the separately spatialised source inside Soundstage (the app's Windows
    /// volume is not touched).
    pub mute: bool,
}

/// A session Soundstage muted for a solo, and whether it was muted before.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
pub struct RestoreEntry {
    /// The session's key (a hash of Windows' session instance identifier).
    pub session: String,
    pub pid: u32,
    /// The executable's name without folders, to find the app again if its session was
    /// replaced (Windows may remember an app's mute between sessions).
    pub exe: String,
    pub was_muted: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct MixerConfig {
    pub groups: Vec<GroupConfig>,
    pub rules: Vec<RuleConfig>,
    pub apps: Vec<AppConfig>,
    /// Session mutes made by a solo that have not been undone yet. Undone at the next
    /// start if Soundstage stopped while a solo was on.
    pub restore: Vec<RestoreEntry>,
}

fn group(name: &str, azimuth: f64, elevation: f64, distance: f64, width: f64) -> GroupConfig {
    GroupConfig {
        name: name.into(),
        azimuth,
        elevation,
        distance,
        width,
        ..Default::default()
    }
}

fn rule(exe: &str, group: &str) -> RuleConfig {
    RuleConfig {
        exe: exe.into(),
        group: group.into(),
    }
}

impl Default for MixerConfig {
    fn default() -> Self {
        MixerConfig {
            groups: vec![
                group("Gaming", 0.0, 0.0, REFERENCE_DISTANCE, DEFAULT_WIDTH),
                // Voices just in front, slightly up and a little closer, nearly mono.
                group("Communication", 0.0, 10.0, 1.5, 20.0),
                // A front stereo pair, like speakers on a desk.
                group("Music", 0.0, 0.0, 2.5, DEFAULT_WIDTH),
                group("Browser", 0.0, 0.0, REFERENCE_DISTANCE, 40.0),
            ],
            rules: vec![
                rule("discord.exe", "Communication"),
                rule("ms-teams.exe", "Communication"),
                rule("teams.exe", "Communication"),
                rule("zoom.exe", "Communication"),
                rule("slack.exe", "Communication"),
                rule("skype.exe", "Communication"),
                rule("spotify.exe", "Music"),
                rule("applemusic.exe", "Music"),
                rule("itunes.exe", "Music"),
                rule("tidal.exe", "Music"),
                rule("foobar2000.exe", "Music"),
                rule("musicbee.exe", "Music"),
                rule("aimp.exe", "Music"),
                rule("chrome.exe", "Browser"),
                rule("msedge.exe", "Browser"),
                rule("firefox.exe", "Browser"),
                rule("brave.exe", "Browser"),
                rule("opera.exe", "Browser"),
                rule("vivaldi.exe", "Browser"),
            ],
            apps: Vec::new(),
            restore: Vec::new(),
        }
    }
}

/// "Discord.exe", "C:\x\discord.EXE" and "discord" all give "discord".
pub fn exe_key(exe: &str) -> String {
    let base = exe.rsplit(['\\', '/']).next().unwrap_or(exe).trim();
    let lower = base.to_lowercase();
    lower
        .strip_suffix(".exe")
        .map(str::to_string)
        .unwrap_or(lower)
}

fn finite_or(v: f64, fallback: f64) -> f64 {
    if v.is_finite() {
        v
    } else {
        fallback
    }
}

pub fn wrap_azimuth(az: f64) -> f64 {
    let az = finite_or(az, 0.0);
    az - 360.0 * (az / 360.0).round()
}
pub fn clamp_elevation(el: f64) -> f64 {
    finite_or(el, 0.0).clamp(-90.0, 90.0)
}
pub fn clamp_distance(d: f64) -> f64 {
    finite_or(d, REFERENCE_DISTANCE).clamp(MIN_DISTANCE, MAX_DISTANCE)
}
pub fn clamp_gain(g: f64) -> f64 {
    finite_or(g, 0.0).clamp(MIN_GAIN_DB, MAX_GAIN_DB)
}
pub fn clamp_width(w: f64) -> f64 {
    finite_or(w, DEFAULT_WIDTH).clamp(0.0, MAX_WIDTH)
}

/// A group name the user may give: 1 to 40 characters, trimmed, no control characters.
pub fn check_name(name: &str) -> Result<String, String> {
    let t = name.trim();
    if t.is_empty() || t.chars().count() > MAX_NAME_CHARS {
        return Err(format!(
            "a group name needs 1 to {} characters",
            MAX_NAME_CHARS
        ));
    }
    if t.chars().any(char::is_control) {
        return Err("a group name cannot contain control characters".into());
    }
    Ok(t.to_string())
}

/// An executable name the user may give in a rule: a file name without folders.
pub fn check_exe(exe: &str) -> Result<String, String> {
    let t = exe.trim();
    if t.is_empty() || t.chars().count() > MAX_EXE_CHARS {
        return Err(format!(
            "an executable name needs 1 to {} characters",
            MAX_EXE_CHARS
        ));
    }
    if t.contains(['\\', '/', ':']) || t.chars().any(char::is_control) {
        return Err("give the executable's file name only, such as discord.exe".into());
    }
    let key = exe_key(t);
    if key.is_empty() {
        return Err("give the executable's file name, such as discord.exe".into());
    }
    Ok(format!("{}.exe", key))
}

/// Where and how loud an app plays when it is spatialised separately, as resolved from
/// its own choices, its group and the defaults.
#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub group: Option<String>,
    pub spatialise: bool,
    pub azimuth: f64,
    pub elevation: f64,
    pub distance: f64,
    pub gain_db: f64,
    pub width: f64,
    pub mute: bool,
}

impl MixerConfig {
    /// Clamps values into range, drops entries with unusable names, duplicates (the first
    /// wins) and entries over the limits, and drops rules and app choices that name a
    /// group that does not exist. Returns true if anything changed.
    pub fn sanitize(&mut self) -> bool {
        let before = self.clone();
        let mut groups: Vec<GroupConfig> = Vec::new();
        for g in self.groups.drain(..) {
            let Ok(name) = check_name(&g.name) else {
                continue;
            };
            if groups.len() >= MAX_GROUPS
                || groups.iter().any(|x| x.name.eq_ignore_ascii_case(&name))
            {
                continue;
            }
            groups.push(GroupConfig {
                name,
                azimuth: wrap_azimuth(g.azimuth),
                elevation: clamp_elevation(g.elevation),
                distance: clamp_distance(g.distance),
                gain_db: clamp_gain(g.gain_db),
                width: clamp_width(g.width),
                spatialise: g.spatialise,
            });
        }
        self.groups = groups;
        let canonical = |name: &str, groups: &[GroupConfig]| {
            groups
                .iter()
                .find(|g| g.name.eq_ignore_ascii_case(name.trim()))
                .map(|g| g.name.clone())
        };

        let mut rules: Vec<RuleConfig> = Vec::new();
        for r in self.rules.drain(..) {
            let (Ok(exe), Some(group)) = (check_exe(&r.exe), canonical(&r.group, &self.groups))
            else {
                continue;
            };
            if rules.len() >= MAX_RULES || rules.iter().any(|x| exe_key(&x.exe) == exe_key(&exe)) {
                continue;
            }
            rules.push(RuleConfig { exe, group });
        }
        self.rules = rules;

        let mut apps: Vec<AppConfig> = Vec::new();
        for a in self.apps.drain(..) {
            let Ok(exe) = check_exe(&a.exe) else { continue };
            if apps.len() >= MAX_APPS || apps.iter().any(|x| exe_key(&x.exe) == exe_key(&exe)) {
                continue;
            }
            apps.push(AppConfig {
                exe,
                group: a.group.as_deref().and_then(|g| canonical(g, &self.groups)),
                spatialise: a.spatialise,
                azimuth: a.azimuth.map(wrap_azimuth),
                elevation: a.elevation.map(clamp_elevation),
                distance: a.distance.map(clamp_distance),
                gain_db: a.gain_db.map(clamp_gain),
                width: a.width.map(clamp_width),
                mute: a.mute,
            });
        }
        // Choices that say nothing beyond the defaults are not kept.
        apps.retain(|a| !a.is_empty());
        self.apps = apps;

        let mut restore: Vec<RestoreEntry> = Vec::new();
        for r in self.restore.drain(..) {
            if r.session.is_empty()
                || r.session.len() > 64
                || r.exe.chars().count() > MAX_EXE_CHARS
                || restore.len() >= MAX_RESTORE
                || restore.iter().any(|x| x.session == r.session)
            {
                continue;
            }
            restore.push(r);
        }
        self.restore = restore;
        *self != before
    }

    pub fn group(&self, name: &str) -> Option<&GroupConfig> {
        self.groups
            .iter()
            .find(|g| g.name.eq_ignore_ascii_case(name))
    }

    pub fn app(&self, exe: &str) -> Option<&AppConfig> {
        let key = exe_key(exe);
        self.apps.iter().find(|a| exe_key(&a.exe) == key)
    }

    /// The app's entry, created if it has none yet.
    pub fn app_mut(&mut self, exe: &str) -> Result<&mut AppConfig, String> {
        let exe = check_exe(exe)?;
        let key = exe_key(&exe);
        if let Some(i) = self.apps.iter().position(|a| exe_key(&a.exe) == key) {
            return Ok(&mut self.apps[i]);
        }
        if self.apps.len() >= MAX_APPS {
            return Err(format!(
                "at most {} apps can have their own settings",
                MAX_APPS
            ));
        }
        self.apps.push(AppConfig {
            exe,
            ..Default::default()
        });
        let last = self.apps.len() - 1;
        Ok(&mut self.apps[last])
    }

    /// The group an executable belongs to: the app's own choice, else the first rule that
    /// names it.
    pub fn group_of(&self, exe: &str) -> Option<&GroupConfig> {
        let key = exe_key(exe);
        if key.is_empty() {
            return None;
        }
        if let Some(g) = self
            .app(exe)
            .and_then(|a| a.group.as_deref())
            .and_then(|g| self.group(g))
        {
            return Some(g);
        }
        self.rules
            .iter()
            .find(|r| exe_key(&r.exe) == key)
            .and_then(|r| self.group(&r.group))
    }

    /// Everything about how an app is spatialised separately.
    pub fn placement(&self, exe: &str) -> Placement {
        let base = GroupConfig::default();
        let g = self.group_of(exe).unwrap_or(&base);
        let a = self.app(exe);
        let pick = |own: Option<f64>, from_group: f64| own.unwrap_or(from_group);
        Placement {
            group: self.group_of(exe).map(|g| g.name.clone()),
            spatialise: a.and_then(|a| a.spatialise).unwrap_or(g.spatialise),
            azimuth: pick(a.and_then(|a| a.azimuth), g.azimuth),
            elevation: pick(a.and_then(|a| a.elevation), g.elevation),
            distance: pick(a.and_then(|a| a.distance), g.distance),
            gain_db: pick(a.and_then(|a| a.gain_db), g.gain_db),
            width: pick(a.and_then(|a| a.width), g.width),
            mute: a.map(|a| a.mute).unwrap_or(false),
        }
    }

    /// Removes a group, and the rules and app choices that pointed at it.
    pub fn remove_group(&mut self, name: &str) -> bool {
        let n = self.groups.len();
        self.groups.retain(|g| !g.name.eq_ignore_ascii_case(name));
        if self.groups.len() == n {
            return false;
        }
        self.rules.retain(|r| !r.group.eq_ignore_ascii_case(name));
        for a in self.apps.iter_mut() {
            if a.group
                .as_deref()
                .map(|g| g.eq_ignore_ascii_case(name))
                .unwrap_or(false)
            {
                a.group = None;
            }
        }
        self.apps.retain(|a| !a.is_empty());
        true
    }
}

impl AppConfig {
    fn is_empty(&self) -> bool {
        self.group.is_none()
            && self.spatialise.is_none()
            && self.azimuth.is_none()
            && self.elevation.is_none()
            && self.distance.is_none()
            && self.gain_db.is_none()
            && self.width.is_none()
            && !self.mute
    }
}

impl GroupConfig {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "name": self.name, "azimuth": self.azimuth, "elevation": self.elevation, "distance": self.distance,
            "gainDb": self.gain_db, "width": self.width, "spatialise": self.spatialise,
        })
    }
}

impl MixerConfig {
    /// The configuration as the app sees it (camelCase).
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "groups": self.groups.iter().map(GroupConfig::to_json).collect::<Vec<_>>(),
            "rules": self.rules.iter().map(|r| serde_json::json!({ "exe": r.exe, "group": r.group })).collect::<Vec<_>>(),
            "apps": self.apps.iter().map(|a| serde_json::json!({
                "exe": a.exe, "group": a.group, "spatialise": a.spatialise, "azimuth": a.azimuth, "elevation": a.elevation,
                "distance": a.distance, "gainDb": a.gain_db, "width": a.width, "mute": a.mute,
            })).collect::<Vec<_>>(),
            "soloPending": !self.restore.is_empty(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exe_names_match_without_case_folders_or_extension() {
        assert_eq!(exe_key("Discord.exe"), "discord");
        assert_eq!(
            exe_key("C:\\Program Files\\Spotify\\Spotify.EXE"),
            "spotify"
        );
        assert_eq!(exe_key("firefox"), "firefox");
        assert_eq!(exe_key("/usr/bin/app.exe"), "app");
        assert_eq!(check_exe(" Discord.EXE ").unwrap(), "discord.exe");
        assert_eq!(check_exe("game").unwrap(), "game.exe");
        assert!(check_exe("C:\\x\\a.exe").is_err());
        assert!(check_exe("").is_err());
        assert!(check_exe(".exe").is_err());
        assert!(check_name("  ").is_err());
        assert!(check_name(&"x".repeat(MAX_NAME_CHARS + 1)).is_err());
        assert_eq!(check_name(" Calls ").unwrap(), "Calls");
    }

    #[test]
    fn defaults_sort_common_apps_into_groups() {
        let c = MixerConfig::default();
        assert_eq!(
            c.group_of("Discord.exe").map(|g| g.name.as_str()),
            Some("Communication")
        );
        assert_eq!(
            c.group_of("spotify").map(|g| g.name.as_str()),
            Some("Music")
        );
        assert_eq!(
            c.group_of("msedge.exe").map(|g| g.name.as_str()),
            Some("Browser")
        );
        assert!(c.group_of("unknown-game.exe").is_none());
        let p = c.placement("discord.exe");
        assert_eq!(p.group.as_deref(), Some("Communication"));
        assert!(p.elevation > 0.0 && p.distance < REFERENCE_DISTANCE);
        assert!(!p.spatialise, "nothing is separated until the user asks");
        let mut copy = c.clone();
        assert!(!copy.sanitize(), "the defaults are already valid");
    }

    #[test]
    fn app_choices_override_group_values() {
        let mut c = MixerConfig::default();
        {
            let a = c.app_mut("Spotify.exe").unwrap();
            a.azimuth = Some(-45.0);
            a.spatialise = Some(true);
        }
        let p = c.placement("spotify.exe");
        assert_eq!(p.azimuth, -45.0);
        assert!(p.spatialise);
        assert_eq!(p.distance, 2.5, "the rest still comes from the Music group");
        // A group chosen for the app beats the rules.
        c.app_mut("spotify").unwrap().group = Some("Browser".into());
        assert_eq!(c.placement("spotify").group.as_deref(), Some("Browser"));
        assert_eq!(c.apps.len(), 1);
    }

    #[test]
    fn sanitize_clamps_and_drops_bad_entries() {
        let mut c = MixerConfig {
            groups: vec![
                GroupConfig {
                    name: "A".into(),
                    azimuth: 270.0,
                    elevation: 120.0,
                    distance: 100.0,
                    gain_db: -99.0,
                    width: 400.0,
                    spatialise: true,
                },
                GroupConfig {
                    name: "a".into(),
                    ..Default::default()
                }, // duplicate, any case
                GroupConfig {
                    name: "".into(),
                    ..Default::default()
                },
                GroupConfig {
                    name: "Nan".into(),
                    azimuth: f64::NAN,
                    distance: f64::INFINITY,
                    ..Default::default()
                },
            ],
            rules: vec![
                rule("x.exe", "a"),
                rule("X", "A"),
                rule("y.exe", "missing"),
                rule("C:\\z.exe", "A"),
            ],
            apps: vec![
                AppConfig {
                    exe: "x.exe".into(),
                    group: Some("gone".into()),
                    azimuth: Some(-190.0),
                    ..Default::default()
                },
                AppConfig {
                    exe: "empty.exe".into(),
                    ..Default::default()
                },
            ],
            restore: vec![
                RestoreEntry {
                    session: "k".into(),
                    pid: 1,
                    ..Default::default()
                },
                RestoreEntry {
                    session: "k".into(),
                    pid: 2,
                    was_muted: true,
                    ..Default::default()
                },
                RestoreEntry::default(),
            ],
        };
        assert!(c.sanitize());
        assert_eq!(c.groups.len(), 2);
        let a = &c.groups[0];
        assert_eq!(
            (a.azimuth, a.elevation, a.distance, a.gain_db, a.width),
            (-90.0, 90.0, MAX_DISTANCE, MIN_GAIN_DB, MAX_WIDTH)
        );
        assert_eq!(
            (c.groups[1].azimuth, c.groups[1].distance),
            (0.0, REFERENCE_DISTANCE)
        );
        assert_eq!(c.rules, vec![rule("x.exe", "A")]);
        assert_eq!(c.apps.len(), 1);
        assert_eq!(c.apps[0].group, None);
        assert_eq!(c.apps[0].azimuth, Some(170.0));
        assert_eq!(c.restore.len(), 1);
        assert!(
            !c.clone().sanitize(),
            "sanitizing twice changes nothing more"
        );
    }

    #[test]
    fn removing_a_group_removes_what_pointed_at_it() {
        let mut c = MixerConfig::default();
        c.app_mut("spotify").unwrap().group = Some("Music".into());
        c.app_mut("chrome").unwrap().azimuth = Some(10.0);
        assert!(c.remove_group("music"));
        assert!(!c.remove_group("music"));
        assert!(c.rules.iter().all(|r| r.group != "Music"));
        assert!(
            c.app("spotify").is_none(),
            "an app entry left with nothing is dropped"
        );
        assert_eq!(c.app("chrome").and_then(|a| a.azimuth), Some(10.0));
        assert!(c.group_of("spotify").is_none());
    }

    #[test]
    fn settings_round_trip_with_pascal_case_keys() {
        let c = MixerConfig::default();
        let v = serde_json::to_value(&c).unwrap();
        assert!(
            v.get("Groups").is_some() && v.get("Rules").is_some() && v.get("Restore").is_some()
        );
        assert!(v["Groups"][0].get("GainDb").is_some());
        let back: MixerConfig = serde_json::from_value(v).unwrap();
        assert_eq!(back, c);
        // Missing keys take defaults; an empty object is the default configuration.
        let empty: MixerConfig = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(empty, MixerConfig::default());
        let partial: MixerConfig =
            serde_json::from_value(serde_json::json!({"Groups": [{"Name": "Only"}]})).unwrap();
        assert_eq!(partial.groups.len(), 1);
        assert_eq!(partial.groups[0].distance, REFERENCE_DISTANCE);
    }
}

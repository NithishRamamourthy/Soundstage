//! The platform-independent half of the mixer: what one Windows audio session looks like,
//! how sessions are gathered into apps, the subscription and its rate limit, which
//! sessions a solo mutes, and the routing status shown for each app.

use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    Active,
    Inactive,
    Expired,
}

impl SessionState {
    pub fn name(self) -> &'static str {
        match self {
            SessionState::Active => "active",
            SessionState::Inactive => "inactive",
            SessionState::Expired => "expired",
        }
    }
    /// From Windows' AudioSessionState value (0 inactive, 1 active, 2 expired).
    pub fn from_raw(v: i32) -> SessionState {
        match v {
            1 => SessionState::Active,
            2 => SessionState::Expired,
            _ => SessionState::Inactive,
        }
    }
}

/// Which device a session plays to, as Soundstage sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceRole {
    /// The virtual device Soundstage captures: the app is in the spatial mix.
    Capture,
    /// The headphones: the app plays straight to them, not through Soundstage.
    Headphones,
    Other,
}

impl DeviceRole {
    pub fn name(self) -> &'static str {
        match self {
            DeviceRole::Capture => "capture",
            DeviceRole::Headphones => "headphones",
            DeviceRole::Other => "other",
        }
    }
}

/// One audio session as last read from Windows. Peak, volume and mute are what Windows
/// reports (measured by its audio engine), never estimates.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionInfo {
    /// A short stable key: a hash of Windows' session instance identifier (which holds
    /// the executable's full path, so it is never shown).
    pub key: String,
    pub pid: u32,
    /// The executable's file name without folders or ".exe" (empty if Windows would not
    /// say).
    pub exe: String,
    /// The session's own display name, if it set one.
    pub display_name: String,
    /// The icon resource's file name (no folders), if the session set one.
    pub icon: Option<String>,
    pub state: SessionState,
    /// 0..1 (None if the session has no meter).
    pub peak: Option<f32>,
    /// 0..1 (None if the session has no volume control).
    pub volume: Option<f32>,
    pub muted: Option<bool>,
    pub device_id: String,
    pub device_name: String,
    pub role: DeviceRole,
    /// Windows' system sounds session.
    pub system: bool,
    /// Soundstage's own engine (its output to the headphones).
    pub own: bool,
}

/// A short key for a session from Windows' session instance identifier.
pub fn session_key(instance_id: &str) -> String {
    crate::dsp::sha256::hex(instance_id.as_bytes())[..16].to_string()
}

/// The file name without folders and without ".exe", keeping its case for display.
pub fn exe_stem(path: &str) -> String {
    let base = path.rsplit(['\\', '/']).next().unwrap_or(path).trim();
    if base.len() >= 4 && base[base.len() - 4..].eq_ignore_ascii_case(".exe") {
        base[..base.len() - 4].to_string()
    } else {
        base.to_string()
    }
}

/// The file name part of an icon resource path such as
/// "@%SystemRoot%\System32\SndVolSSO.dll,-101" ("SndVolSSO.dll,-101"). None when empty.
pub fn icon_name(path: &str) -> Option<String> {
    let t = path.trim().trim_start_matches('@');
    if t.is_empty() {
        return None;
    }
    Some(t.rsplit(['\\', '/']).next().unwrap_or(t).to_string())
}

/// What the app list shows for a session that set no usable display name.
pub fn display_name(own: &str, exe: &str, system: bool) -> String {
    if system {
        return "System sounds".into();
    }
    let t = own.trim();
    // "@file.dll,-123" is a resource reference, not a name.
    if !t.is_empty() && !t.starts_with('@') {
        return t.to_string();
    }
    if !exe.is_empty() {
        return exe.to_string();
    }
    "Unknown app".into()
}

/// One app (one process) and its sessions on every device.
#[derive(Clone, Debug, PartialEq)]
pub struct AppEntry {
    pub pid: u32,
    pub exe: String,
    pub name: String,
    pub icon: Option<String>,
    pub system: bool,
    pub own: bool,
    pub sessions: Vec<SessionInfo>,
}

impl AppEntry {
    pub fn state(&self) -> SessionState {
        if self
            .sessions
            .iter()
            .any(|s| s.state == SessionState::Active)
        {
            SessionState::Active
        } else if self
            .sessions
            .iter()
            .any(|s| s.state == SessionState::Inactive)
        {
            SessionState::Inactive
        } else {
            SessionState::Expired
        }
    }
    /// The loudest session's peak (None if no session has a meter).
    pub fn peak(&self) -> Option<f32> {
        self.sessions
            .iter()
            .filter_map(|s| s.peak)
            .fold(None, |m, p| Some(m.map_or(p, |m: f32| m.max(p))))
    }
    /// The session the app's slider stands for: the one on the capture device, else the
    /// first with a volume control.
    pub fn main_session(&self) -> Option<&SessionInfo> {
        self.sessions
            .iter()
            .find(|s| s.role == DeviceRole::Capture && s.volume.is_some())
            .or_else(|| self.sessions.iter().find(|s| s.volume.is_some()))
    }
    pub fn on(&self, role: DeviceRole) -> bool {
        self.sessions
            .iter()
            .any(|s| s.role == role && s.state != SessionState::Expired)
    }
    /// Playing (active) on a device of this role right now.
    pub fn active_on(&self, role: DeviceRole) -> bool {
        self.sessions
            .iter()
            .any(|s| s.role == role && s.state == SessionState::Active)
    }
}

/// Gathers sessions into one entry per process, system sounds first, then apps that are
/// playing, then by name. Expired sessions are left out.
pub fn group_apps(sessions: &[SessionInfo]) -> Vec<AppEntry> {
    let mut apps: Vec<AppEntry> = Vec::new();
    for s in sessions.iter().filter(|s| s.state != SessionState::Expired) {
        // System sounds have process id 0; keep them as one entry of their own.
        let at = apps
            .iter()
            .position(|a| a.pid == s.pid && a.system == s.system);
        match at {
            Some(i) => {
                let a = &mut apps[i];
                if a.icon.is_none() {
                    a.icon = s.icon.clone();
                }
                if a.name == a.exe
                    && !s.display_name.trim().is_empty()
                    && !s.display_name.starts_with('@')
                {
                    a.name = s.display_name.trim().to_string();
                }
                a.sessions.push(s.clone());
            }
            None => apps.push(AppEntry {
                pid: s.pid,
                exe: s.exe.clone(),
                name: display_name(&s.display_name, &s.exe, s.system),
                icon: s.icon.clone(),
                system: s.system,
                own: s.own,
                sessions: vec![s.clone()],
            }),
        }
    }
    apps.sort_by(|a, b| {
        let rank = |x: &AppEntry| {
            if x.system {
                0
            } else if x.state() == SessionState::Active {
                1
            } else {
                2
            }
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then(a.pid.cmp(&b.pid))
    });
    apps
}

/// Clamps a volume to 0..1.
pub fn clamp_volume(v: f64) -> Option<f32> {
    if v.is_finite() {
        Some(v.clamp(0.0, 1.0) as f32)
    } else {
        None
    }
}

// ----------------------------------------------------------------- subscription

/// The app asks for `mixer` events while the mixer page is open. A subscription lapses
/// after `TTL` unless renewed, so a window that went away without saying so does not keep
/// the engine scanning; events are sent at most every `MIN_INTERVAL`.
#[derive(Clone, Debug, Default)]
pub struct Subscription {
    until: Option<Instant>,
    last_emit: Option<Instant>,
}

impl Subscription {
    pub const TTL: Duration = Duration::from_secs(60);
    /// About five events a second.
    pub const MIN_INTERVAL: Duration = Duration::from_millis(190);

    pub fn set(&mut self, now: Instant, on: bool) {
        self.until = if on { Some(now + Self::TTL) } else { None };
        if !on {
            self.last_emit = None;
        }
    }
    pub fn active(&self, now: Instant) -> bool {
        self.until.map(|u| now < u).unwrap_or(false)
    }
    /// True (and remembered) when an event may be sent now.
    pub fn take_due(&mut self, now: Instant) -> bool {
        if !self.active(now) {
            return false;
        }
        match self.last_emit {
            Some(t) if now.duration_since(t) < Self::MIN_INTERVAL => false,
            _ => {
                self.last_emit = Some(now);
                true
            }
        }
    }
}

// ------------------------------------------------------------------------- solo

/// The sessions a solo of process `pid` mutes: every other session that can be muted and
/// is not muted already, except Soundstage's own (sessions already muted stay as they
/// are, so undoing the solo has nothing to restore for them).
pub fn solo_targets<'a>(
    sessions: &'a [SessionInfo],
    pid: u32,
    already: &[String],
) -> Vec<&'a SessionInfo> {
    sessions
        .iter()
        .filter(|s| {
            s.state != SessionState::Expired
                && !s.own
                && s.pid != pid
                && s.muted == Some(false)
                && !already.contains(&s.key)
        })
        .filter(|s| !(pid == 0 && s.system)) // soloing system sounds keeps them
        .collect()
}

// ---------------------------------------------------------------------- routing

/// What is known about an app's separate capture.
#[derive(Clone, Debug, PartialEq)]
pub enum SeparateState {
    /// Not asked for.
    Off,
    /// Asked for, but this Windows build or this engine cannot do it.
    Unsupported(String),
    /// Asked for; waiting for spatial audio to run (or for a free source slot).
    Waiting(String),
    Starting,
    Running,
    Failed(String),
}

/// Whether an app is heard through the main mix as well, read from where its sessions play
/// (Windows marks a session Active while its stream runs). This is what makes a separated
/// app "heard twice", and what the placement guide on the mixer page waits for.
#[derive(Clone, Debug, PartialEq)]
pub enum MainMix {
    /// Playing to the capture device (so in the main loopback stream) or straight to the
    /// headphones. Capture is named first when it is both.
    Heard(DeviceRole),
    /// Playing only to other devices: the device of the first such session.
    Clear(String),
    /// No session is playing right now (the app is silent or paused), so where it will
    /// play cannot be told yet.
    Unknown,
}

/// Where an app is heard now (see `MainMix`).
pub fn main_mix(app: &AppEntry) -> MainMix {
    if app.active_on(DeviceRole::Capture) {
        return MainMix::Heard(DeviceRole::Capture);
    }
    if app.active_on(DeviceRole::Headphones) {
        return MainMix::Heard(DeviceRole::Headphones);
    }
    match app
        .sessions
        .iter()
        .find(|s| s.role == DeviceRole::Other && s.state == SessionState::Active)
    {
        Some(s) => MainMix::Clear(s.device_name.clone()),
        None => MainMix::Unknown,
    }
}

impl MainMix {
    /// `{"state": "heard" | "clear" | "unknown", "via": "capture" | "headphones" | null,
    /// "device": name | null}` (docs/app-mixer.md).
    pub fn to_json(&self) -> Value {
        match self {
            MainMix::Heard(role) => {
                json!({ "state": "heard", "via": role.name(), "device": Value::Null })
            }
            MainMix::Clear(device) => {
                json!({ "state": "clear", "via": Value::Null, "device": device })
            }
            MainMix::Unknown => {
                json!({ "state": "unknown", "via": Value::Null, "device": Value::Null })
            }
        }
    }
}

/// The playback devices for the mixer event's `outputs`: each one's name, its role, whether
/// its name looks like a virtual device, and the other apps playing to it now (pid and
/// name; Soundstage's own output and system sounds left out). The mixer page picks from
/// these the device it suggests for a separated app. No device ids are sent.
pub fn outputs_json(
    devices: &[(&str, &str)],
    capture_id: Option<&str>,
    headphones_id: Option<&str>,
    apps: &[AppEntry],
) -> Vec<Value> {
    devices
        .iter()
        .map(|(id, name)| {
            let role = if Some(*id) == capture_id {
                DeviceRole::Capture
            } else if Some(*id) == headphones_id {
                DeviceRole::Headphones
            } else {
                DeviceRole::Other
            };
            let playing: Vec<Value> = apps
                .iter()
                .filter(|a| {
                    !a.own
                        && !a.system
                        && a.sessions
                            .iter()
                            .any(|s| s.device_id == *id && s.state == SessionState::Active)
                })
                .map(|a| json!({ "pid": a.pid, "name": a.name }))
                .collect();
            json!({
                "name": name,
                "role": role.name(),
                "virtual": crate::wasapi::looks_virtual_name(name),
                "playing": playing,
            })
        })
        .collect()
}

/// The routing status of one app, as a code and a sentence for the window.
pub fn routing_status(
    app: &AppEntry,
    separate: &SeparateState,
    engine_running: bool,
) -> (&'static str, String) {
    if app.own {
        return ("self", "Soundstage's own output to your headphones.".into());
    }
    let on_capture = app.on(DeviceRole::Capture);
    let on_headphones = app.on(DeviceRole::Headphones);
    match separate {
        SeparateState::Off => {}
        SeparateState::Unsupported(why) => return ("unsupported", why.clone()),
        SeparateState::Waiting(why) => return ("separateWaiting", why.clone()),
        SeparateState::Starting => {
            return ("separateStarting", "Starting the separate capture…".into())
        }
        SeparateState::Failed(why) => {
            return (
                "separateFailed",
                format!("The separate capture failed: {}", why),
            )
        }
        SeparateState::Running => {
            return match main_mix(app) {
                MainMix::Heard(DeviceRole::Headphones) => {
                    ("separateDouble", "Spatialised separately, but the app also plays straight to the headphones, so it is heard twice.".into())
                }
                MainMix::Heard(_) => (
                    "separateDouble",
                    "Spatialised separately, but the app also plays to the capture device, so it is heard twice. In Windows' volume mixer, set this app's output to another device that nobody listens to.".into(),
                ),
                MainMix::Clear(_) | MainMix::Unknown => ("separate", "Spatialised separately at its own position.".into()),
            };
        }
    }
    if app.system && on_capture {
        return ("main", "System sounds play in the spatial mix.".into());
    }
    if on_capture {
        if engine_running {
            (
                "main",
                "In the spatial mix (plays to the capture device).".into(),
            )
        } else {
            (
                "mainIdle",
                "Plays to the capture device; spatial audio is off.".into(),
            )
        }
    } else if on_headphones {
        (
            "direct",
            "Plays straight to the headphones, not through Soundstage.".into(),
        )
    } else {
        (
            "other",
            "Plays to another device, not through Soundstage.".into(),
        )
    }
}

impl SessionInfo {
    pub fn to_json(&self) -> Value {
        json!({
            "key": self.key,
            "state": self.state.name(),
            "device": self.device_name,
            "deviceRole": self.role.name(),
            "peak": self.peak,
            "volume": self.volume,
            "muted": self.muted,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn session(
        key: &str,
        pid: u32,
        exe: &str,
        role: DeviceRole,
        state: SessionState,
    ) -> SessionInfo {
        SessionInfo {
            key: key.into(),
            pid,
            exe: exe.into(),
            display_name: String::new(),
            icon: None,
            state,
            peak: Some(0.1),
            volume: Some(0.5),
            muted: Some(false),
            device_id: role.name().into(),
            device_name: role.name().into(),
            role,
            system: false,
            own: false,
        }
    }

    #[test]
    fn names_and_icons_never_carry_folders() {
        assert_eq!(
            exe_stem("C:\\Program Files\\Discord\\Discord.exe"),
            "Discord"
        );
        assert_eq!(exe_stem("game.EXE"), "game");
        assert_eq!(exe_stem("noext"), "noext");
        assert_eq!(
            icon_name("@%SystemRoot%\\System32\\SndVolSSO.dll,-101").as_deref(),
            Some("SndVolSSO.dll,-101")
        );
        assert_eq!(icon_name("  "), None);
        assert_eq!(
            display_name("@%SystemRoot%\\x.dll,-5", "", true),
            "System sounds"
        );
        assert_eq!(display_name("@x.dll,-5", "spotify", false), "spotify");
        assert_eq!(
            display_name(" Zoom Meeting ", "zoom", false),
            "Zoom Meeting"
        );
        assert_eq!(display_name("", "", false), "Unknown app");
        let k = session_key("{0.0.0.00000000}.{abc}|\\Device\\HarddiskVolume3\\x.exe%b{1}|1%b42");
        assert_eq!(k.len(), 16);
        assert!(!k.contains('\\'));
        assert_eq!(
            k,
            session_key("{0.0.0.00000000}.{abc}|\\Device\\HarddiskVolume3\\x.exe%b{1}|1%b42")
        );
    }

    #[test]
    fn sessions_group_into_apps_by_process() {
        let mut sys = session("s", 0, "", DeviceRole::Capture, SessionState::Inactive);
        sys.system = true;
        let mut a1 = session(
            "a1",
            10,
            "spotify",
            DeviceRole::Capture,
            SessionState::Inactive,
        );
        a1.peak = Some(0.2);
        let mut a2 = session(
            "a2",
            10,
            "spotify",
            DeviceRole::Headphones,
            SessionState::Active,
        );
        a2.peak = Some(0.7);
        a2.display_name = "Spotify Premium".into();
        let b = session(
            "b",
            20,
            "discord",
            DeviceRole::Capture,
            SessionState::Inactive,
        );
        let gone = session("c", 30, "old", DeviceRole::Capture, SessionState::Expired);
        let apps = group_apps(&[b, a1, gone, a2, sys]);
        assert_eq!(apps.len(), 3, "expired sessions are left out");
        assert!(apps[0].system && apps[0].name == "System sounds");
        assert_eq!(apps[1].pid, 10, "playing apps come before idle ones");
        assert_eq!(
            apps[1].name, "Spotify Premium",
            "a display name replaces the bare exe name"
        );
        assert_eq!(apps[1].sessions.len(), 2);
        assert_eq!(apps[1].state(), SessionState::Active);
        assert_eq!(apps[1].peak(), Some(0.7));
        assert_eq!(
            apps[1].main_session().map(|s| s.key.as_str()),
            Some("a1"),
            "the slider follows the capture-device session"
        );
        assert_eq!(apps[2].name, "discord");
    }

    #[test]
    fn subscription_lapses_and_limits_the_rate() {
        let t0 = Instant::now();
        let mut s = Subscription::default();
        assert!(!s.take_due(t0), "nothing is sent before a subscription");
        s.set(t0, true);
        assert!(s.take_due(t0));
        assert!(
            !s.take_due(t0 + Duration::from_millis(100)),
            "at most about five a second"
        );
        assert!(s.take_due(t0 + Duration::from_millis(200)));
        assert!(s.active(t0 + Duration::from_secs(59)));
        assert!(
            !s.active(t0 + Subscription::TTL),
            "a subscription that is not renewed lapses"
        );
        s.set(t0 + Duration::from_secs(30), true);
        assert!(
            s.active(t0 + Duration::from_secs(80)),
            "renewing extends it"
        );
        s.set(t0, false);
        assert!(!s.take_due(t0 + Duration::from_secs(1)));
    }

    #[test]
    fn solo_mutes_others_but_never_soundstage() {
        let mut own = session(
            "own",
            99,
            "soundstage-engine",
            DeviceRole::Headphones,
            SessionState::Active,
        );
        own.own = true;
        let mut muted = session("m", 3, "x", DeviceRole::Capture, SessionState::Active);
        muted.muted = Some(true);
        let mut nocontrol = session("n", 4, "y", DeviceRole::Capture, SessionState::Active);
        nocontrol.muted = None;
        let list = vec![
            session("a", 1, "solo", DeviceRole::Capture, SessionState::Active),
            session(
                "a2",
                1,
                "solo",
                DeviceRole::Headphones,
                SessionState::Inactive,
            ),
            session("b", 2, "other", DeviceRole::Capture, SessionState::Inactive),
            session("e", 5, "gone", DeviceRole::Capture, SessionState::Expired),
            own,
            muted,
            nocontrol,
        ];
        let mut list = list;
        list.push(session(
            "c",
            6,
            "third",
            DeviceRole::Other,
            SessionState::Active,
        ));
        let keys: Vec<&str> = solo_targets(&list, 1, &[])
            .iter()
            .map(|s| s.key.as_str())
            .collect();
        assert_eq!(
            keys,
            ["b", "c"],
            "already muted, expired, uncontrollable and Soundstage's own sessions are left alone"
        );
        let keys: Vec<&str> = solo_targets(&list, 1, &["b".to_string()])
            .iter()
            .map(|s| s.key.as_str())
            .collect();
        assert_eq!(
            keys,
            ["c"],
            "sessions this solo already muted are not counted twice"
        );
    }

    #[test]
    fn routing_status_says_where_an_app_plays() {
        let app = |sessions: Vec<SessionInfo>| group_apps(&sessions).remove(0);
        let cap = app(vec![session(
            "a",
            1,
            "x",
            DeviceRole::Capture,
            SessionState::Active,
        )]);
        assert_eq!(routing_status(&cap, &SeparateState::Off, true).0, "main");
        assert_eq!(
            routing_status(&cap, &SeparateState::Off, false).0,
            "mainIdle"
        );
        let hp = app(vec![session(
            "a",
            1,
            "x",
            DeviceRole::Headphones,
            SessionState::Inactive,
        )]);
        assert_eq!(routing_status(&hp, &SeparateState::Off, true).0, "direct");
        let other = app(vec![session(
            "a",
            1,
            "x",
            DeviceRole::Other,
            SessionState::Active,
        )]);
        assert_eq!(routing_status(&other, &SeparateState::Off, true).0, "other");
        assert_eq!(
            routing_status(&other, &SeparateState::Running, true).0,
            "separate"
        );
        assert_eq!(
            routing_status(&cap, &SeparateState::Running, true).0,
            "separateDouble",
            "playing to the capture device while separated is heard twice"
        );
        let idle_cap = app(vec![
            session("a", 1, "x", DeviceRole::Capture, SessionState::Inactive),
            session("b", 1, "x", DeviceRole::Other, SessionState::Active),
        ]);
        assert_eq!(
            routing_status(&idle_cap, &SeparateState::Running, true).0,
            "separate",
            "an idle session on the capture device adds nothing"
        );
        assert_eq!(
            routing_status(
                &cap,
                &SeparateState::Unsupported("old Windows".into()),
                true
            ),
            ("unsupported", "old Windows".to_string())
        );
        assert_eq!(
            routing_status(&cap, &SeparateState::Failed("E".into()), true).0,
            "separateFailed"
        );
        let mut own = session(
            "o",
            7,
            "soundstage-engine",
            DeviceRole::Headphones,
            SessionState::Active,
        );
        own.own = true;
        assert_eq!(
            routing_status(&app(vec![own]), &SeparateState::Off, true).0,
            "self"
        );
    }

    #[test]
    fn main_mix_says_whether_an_app_is_still_heard_there() {
        let app = |sessions: Vec<SessionInfo>| group_apps(&sessions).remove(0);
        let mut other = session("o", 1, "x", DeviceRole::Other, SessionState::Active);
        other.device_name = "Speakers (Steam Streaming Speakers)".into();
        let cap = session("c", 1, "x", DeviceRole::Capture, SessionState::Active);
        let hp = session("h", 1, "x", DeviceRole::Headphones, SessionState::Active);
        assert_eq!(
            main_mix(&app(vec![cap.clone()])),
            MainMix::Heard(DeviceRole::Capture)
        );
        assert_eq!(
            main_mix(&app(vec![hp.clone()])),
            MainMix::Heard(DeviceRole::Headphones)
        );
        assert_eq!(
            main_mix(&app(vec![hp.clone(), cap.clone()])),
            MainMix::Heard(DeviceRole::Capture),
            "the capture device is named first"
        );
        assert_eq!(
            main_mix(&app(vec![other.clone(), cap.clone()])),
            MainMix::Heard(DeviceRole::Capture),
            "playing elsewhere as well is still heard twice"
        );
        // Moved in Windows' volume mixer: the old session stays, idle, and a new one plays elsewhere.
        let mut idle_cap = cap.clone();
        idle_cap.state = SessionState::Inactive;
        assert_eq!(
            main_mix(&app(vec![idle_cap.clone(), other.clone()])),
            MainMix::Clear("Speakers (Steam Streaming Speakers)".into())
        );
        // Silent: nothing plays, so it cannot be told yet.
        let mut idle_other = other.clone();
        idle_other.state = SessionState::Inactive;
        assert_eq!(
            main_mix(&app(vec![idle_cap.clone(), idle_other])),
            MainMix::Unknown
        );
        assert_eq!(
            MainMix::Heard(DeviceRole::Capture).to_json(),
            json!({"state": "heard", "via": "capture", "device": null})
        );
        assert_eq!(
            MainMix::Clear("D".into()).to_json(),
            json!({"state": "clear", "via": null, "device": "D"})
        );
        assert_eq!(
            MainMix::Unknown.to_json(),
            json!({"state": "unknown", "via": null, "device": null})
        );
        // The routing status reads the same signal.
        assert_eq!(
            routing_status(&app(vec![hp]), &SeparateState::Running, true).0,
            "separateDouble"
        );
        assert_eq!(
            routing_status(&app(vec![idle_cap]), &SeparateState::Running, true).0,
            "separate"
        );
    }

    #[test]
    fn outputs_list_roles_virtual_names_and_who_plays_there() {
        let mut a = session("a", 1, "game", DeviceRole::Capture, SessionState::Active);
        a.device_id = "cap".into();
        let mut b = session("b", 2, "obs", DeviceRole::Other, SessionState::Active);
        b.device_id = "vb".into();
        let mut c = session("c", 3, "idle", DeviceRole::Other, SessionState::Inactive);
        c.device_id = "steam".into();
        let mut own = session(
            "o",
            9,
            "soundstage-engine",
            DeviceRole::Other,
            SessionState::Active,
        );
        own.device_id = "steam".into();
        own.own = true;
        let mut sys = session("s", 0, "", DeviceRole::Other, SessionState::Active);
        sys.device_id = "steam".into();
        sys.system = true;
        let apps = group_apps(&[a, b, c, own, sys]);
        let devices = [
            ("cap", "Speakers (Virtual Audio Driver)"),
            ("hp", "Headphones (WH-1000XM5 Stereo)"),
            ("steam", "Speakers (Steam Streaming Speakers)"),
            ("vb", "CABLE Input (VB-Audio Virtual Cable)"),
            ("rt", "Speakers (Realtek(R) Audio)"),
        ];
        let out = outputs_json(&devices, Some("cap"), Some("hp"), &apps);
        assert_eq!(out.len(), 5);
        let roles: Vec<&str> = out.iter().map(|o| o["role"].as_str().unwrap()).collect();
        assert_eq!(roles, ["capture", "headphones", "other", "other", "other"]);
        let virt: Vec<bool> = out
            .iter()
            .map(|o| o["virtual"].as_bool().unwrap())
            .collect();
        assert_eq!(virt, [true, false, true, true, false]);
        assert_eq!(out[0]["playing"], json!([{"pid": 1, "name": "game"}]));
        assert_eq!(
            out[2]["playing"],
            json!([]),
            "idle sessions, Soundstage's own output and system sounds do not count"
        );
        assert_eq!(out[3]["playing"], json!([{"pid": 2, "name": "obs"}]));
        assert!(out.iter().all(|o| o.get("id").is_none()), "no device ids");
        assert!(outputs_json(&devices, None, None, &[])
            .iter()
            .all(|o| o["role"] == "other"));
    }

    #[test]
    fn volumes_are_clamped() {
        assert_eq!(clamp_volume(1.5), Some(1.0));
        assert_eq!(clamp_volume(-1.0), Some(0.0));
        assert_eq!(clamp_volume(0.25), Some(0.25));
        assert_eq!(clamp_volume(f64::NAN), None);
        assert_eq!(SessionState::from_raw(1), SessionState::Active);
        assert_eq!(SessionState::from_raw(2), SessionState::Expired);
        assert_eq!(SessionState::from_raw(0), SessionState::Inactive);
    }
}

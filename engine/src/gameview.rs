//! Head movement as the camera in games: turn your head to look at the mirrors.
//!
//! Two ways, chosen in settings ("GameView"):
//! - "smooth": the view follows the head in games with TrackIR or FreeTrack support. While
//!   switched on, the registry entries those games read point at Soundstage's "game-client"
//!   folder; the library there reads the angles from shared memory (gameclient/).
//! - "keys": past a set angle the game's own look-left or look-right key is held, for games
//!   without head tracking. Keys are only pressed while a full-screen window is in front,
//!   so turning your head never types into another program.

use crate::pose::HeadPose;
use heap::Heap;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Mutex;
use std::time::Duration;

#[path = "../gameclient/heap.rs"]
#[allow(dead_code)]
mod heap;

/// How often the pose is passed on while switched on, and how often the switch is checked.
const PERIOD: Duration = Duration::from_millis(8);
const IDLE_PERIOD: Duration = Duration::from_millis(200);
/// A held key is let go once the head is back within this part of the angle, so the view
/// does not flicker at the edge.
const RELEASE_AT: f64 = 0.7;

pub const MODE_SMOOTH: &str = "smooth";
pub const MODE_KEYS: &str = "keys";
const GAIN_RANGE: (f64, f64) = (0.5, 5.0);
const ANGLE_RANGE: (f64, f64) = (8.0, 60.0);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct GameViewConfig {
    pub enabled: bool,
    pub mode: String,
    /// Smooth: how many degrees the view turns for a degree of the head.
    pub gain: f64,
    /// Smooth: for games that turn the other way.
    pub invert_yaw: bool,
    pub invert_pitch: bool,
    /// Keys: how far to turn (degrees) before the key is held.
    pub angle: f64,
    /// Keys: names from `key`; empty until the user picks them, because a guess could steer.
    pub left_key: String,
    pub right_key: String,
}

impl Default for GameViewConfig {
    fn default() -> Self {
        GameViewConfig {
            enabled: false,
            mode: MODE_SMOOTH.into(),
            gain: 2.0,
            invert_yaw: false,
            invert_pitch: false,
            angle: 20.0,
            left_key: String::new(),
            right_key: String::new(),
        }
    }
}

impl GameViewConfig {
    /// Brings values from a hand-edited file into range.
    pub fn sanitized(&self) -> GameViewConfig {
        let d = GameViewConfig::default();
        let num =
            |v: f64, r: (f64, f64), or: f64| if v.is_finite() { v.clamp(r.0, r.1) } else { or };
        let name = |k: &String| key(k).map(|_| k.clone()).unwrap_or_default();
        GameViewConfig {
            enabled: self.enabled,
            mode: if self.mode == MODE_KEYS {
                MODE_KEYS
            } else {
                MODE_SMOOTH
            }
            .into(),
            gain: num(self.gain, GAIN_RANGE, d.gain),
            invert_yaw: self.invert_yaw,
            invert_pitch: self.invert_pitch,
            angle: num(self.angle, ANGLE_RANGE, d.angle),
            left_key: name(&self.left_key),
            right_key: name(&self.right_key),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "enabled": self.enabled,
            "mode": self.mode,
            "gain": self.gain,
            "invertYaw": self.invert_yaw,
            "invertPitch": self.invert_pitch,
            "angle": self.angle,
            "leftKey": self.left_key,
            "rightKey": self.right_key,
        })
    }

    /// Applies a `gameView.setConfig` command: any of enabled, mode, gain, invertYaw,
    /// invertPitch, angle, leftKey and rightKey (types already checked by the protocol). Nothing changes on an error.
    pub fn apply_command(&mut self, args: &Value) -> Result<(), String> {
        let mut next = self.sanitized();
        for (arg, slot) in [
            ("enabled", &mut next.enabled),
            ("invertYaw", &mut next.invert_yaw),
            ("invertPitch", &mut next.invert_pitch),
        ] {
            if let Some(v) = args.get(arg).and_then(Value::as_bool) {
                *slot = v;
            }
        }
        if let Some(m) = args.get("mode").and_then(Value::as_str) {
            if m != MODE_SMOOTH && m != MODE_KEYS {
                return Err(format!("unknown game view mode: {}", m));
            }
            next.mode = m.into();
        }
        if let Some(v) = args.get("gain").and_then(Value::as_f64) {
            next.gain = v;
        }
        if let Some(v) = args.get("angle").and_then(Value::as_f64) {
            next.angle = v;
        }
        for (arg, slot) in [
            ("leftKey", &mut next.left_key),
            ("rightKey", &mut next.right_key),
        ] {
            if let Some(k) = args.get(arg).and_then(Value::as_str) {
                if !k.is_empty() && key(k).is_none() {
                    return Err(format!("unknown key: {}", k));
                }
                *slot = k.into();
            }
        }
        *self = next.sanitized();
        Ok(())
    }
}

/// A key to hold: its Windows virtual key code, and whether it is an "extended" key.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    vk: u16,
    extended: bool,
}

/// The keys that can be chosen: letters, digits, the number pad and the arrows. Nothing
/// that closes, switches or confirms anything.
fn key(name: &str) -> Option<Key> {
    let plain = |vk| {
        Some(Key {
            vk,
            extended: false,
        })
    };
    let extended = |vk| Some(Key { vk, extended: true });
    match name {
        "Left" => extended(0x25),
        "Up" => extended(0x26),
        "Right" => extended(0x27),
        "Down" => extended(0x28),
        _ => match name.as_bytes() {
            [c @ (b'A'..=b'Z' | b'0'..=b'9')] => plain(*c as u16),
            [b'N', b'u', b'm', d @ b'0'..=b'9'] => plain(0x60 + (d - b'0') as u16),
            _ => None,
        },
    }
}

#[derive(Default)]
struct State {
    config: GameViewConfig,
    held: Option<Key>,
    /// The game last got a real pose, so it needs one "straight ahead" when that ends.
    sending: bool,
}

/// What a tick acts on; replaced in tests.
trait Output {
    fn game_in_front(&self) -> bool;
    fn key(&mut self, key: Key, down: bool);
    /// Whether games should find Soundstage as their head tracker.
    fn offer(&mut self, on: bool);
    /// Yaw, pitch and roll in degrees; positive is right, up and right.
    fn view(&mut self, angles: [f64; 3]);
}

impl State {
    fn hold(&mut self, want: Option<Key>, out: &mut impl Output) {
        if self.held == want {
            return;
        }
        if let Some(k) = self.held.take() {
            out.key(k, false);
        }
        if let Some(k) = want {
            out.key(k, true);
            self.held = Some(k);
        }
    }

    fn tick(&mut self, pose: Option<(f64, f64, f64)>, out: &mut impl Output) {
        let pose = pose.filter(|_| self.config.enabled);
        let keys = self.config.mode == MODE_KEYS;

        let mut want = None;
        if let Some((yaw, _, _)) = pose.filter(|_| keys) {
            let (left, right) = (key(&self.config.left_key), key(&self.config.right_key));
            let limit = |k: Option<Key>| {
                let held = k.is_some() && k == self.held;
                self.config.angle * if held { RELEASE_AT } else { 1.0 }
            };
            if yaw <= -limit(left) {
                want = left;
            } else if yaw >= limit(right) {
                want = right;
            }
            if want.is_some() && !out.game_in_front() {
                want = None;
            }
        }
        self.hold(want, out);

        out.offer(self.config.enabled && !keys);
        match pose.filter(|_| !keys) {
            Some((yaw, pitch, roll)) => {
                let gain = |invert: bool| self.config.gain * if invert { -1.0 } else { 1.0 };
                out.view([
                    (yaw * gain(self.config.invert_yaw)).clamp(-180.0, 180.0),
                    (pitch * gain(self.config.invert_pitch)).clamp(-90.0, 90.0),
                    roll,
                ]);
                self.sending = true;
            }
            None if self.sending => {
                out.view([0.0; 3]);
                self.sending = false;
            }
            None => {}
        }
    }
}

#[derive(Default)]
pub struct GameView {
    state: Mutex<State>,
}

impl GameView {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn configure(&self, config: &GameViewConfig) {
        self.lock().config = config.sanitized();
    }

    /// Runs until `stopped`; `live` says whether the pose is current (a session runs with
    /// head tracking on). Lets go of any held key before returning.
    pub fn run(&self, pose: &HeadPose, live: impl Fn() -> bool, stopped: impl Fn() -> bool) {
        let mut out = System::default();
        while !stopped() {
            let on = {
                let mut s = self.lock();
                let angles = if s.config.enabled && live() {
                    pose.head_angles()
                } else {
                    None
                };
                s.tick(angles, &mut out);
                s.config.enabled
            };
            std::thread::sleep(if on { PERIOD } else { IDLE_PERIOD });
        }
        self.lock().tick(None, &mut out);
        out.offer(false);
    }
}

/// The folder with the files games load, next to this program. None if it is incomplete.
fn client_folder() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.with_file_name("game-client");
    ["NPClient64.dll", "freetrackclient64.dll", "TrackIR.exe"]
        .iter()
        .all(|f| dir.join(f).is_file())
        .then_some(dir)
}

/// Whether the smooth view can work in this copy of Soundstage.
pub fn client_installed() -> bool {
    client_folder().is_some()
}

#[derive(Default)]
struct System {
    heap: Option<&'static Heap>,
    offered: bool,
    /// What the registry entries held before, put back afterwards.
    entries: Vec<registry::Entry>,
    companion: Option<Child>,
}

impl Drop for System {
    fn drop(&mut self) {
        self.offer(false);
    }
}

impl Output for System {
    fn game_in_front(&self) -> bool {
        full_screen_in_front()
    }
    fn key(&mut self, key: Key, down: bool) {
        send_key(key, down);
    }
    fn offer(&mut self, on: bool) {
        if on == self.offered {
            return;
        }
        self.offered = on;
        if !on {
            for e in self.entries.drain(..) {
                e.restore();
            }
            if let Some(mut c) = self.companion.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
            return;
        }
        let Some(dir) = client_folder() else {
            crate::service::protocol::log("Game view: the game-client folder is missing.");
            return;
        };
        // Before games are told, so they find the memory with its first values.
        self.heap = open_heap();
        // Games append the file name, so the folder ends with a slash (as opentrack writes it).
        let path = format!("{}/", dir.display()).replace('\\', "/");
        self.entries = registry::point_at(&path);
        self.companion = std::process::Command::new(dir.join("TrackIR.exe"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok();
    }

    fn view(&mut self, angles: [f64; 3]) {
        if let Some(h) = self.heap {
            write_pose(h, angles);
        }
    }
}

/// Writes a pose in FreeTrack's terms: radians, with yaw and pitch the other way round.
fn write_pose(h: &Heap, [yaw, pitch, roll]: [f64; 3]) {
    let radians = [-yaw, -pitch, roll].map(|v| (v.to_radians() as f32).to_bits());
    for (i, v) in radians.into_iter().enumerate() {
        h.data[heap::POSE + i].store(v, Relaxed);
        h.data[heap::RAW_POSE + i].store(v, Relaxed);
    }
    // A game that has just registered waits for its number to come back.
    h.game_id_echo.store(h.game_id.load(Relaxed), Relaxed);
    h.data[heap::DATA_ID].fetch_add(1, Relaxed);
}

#[cfg(desktop)]
fn open_heap() -> Option<&'static Heap> {
    let h = Heap::open()?;
    h.data[heap::CAM_WIDTH].store(100, Relaxed);
    h.data[heap::CAM_HEIGHT].store(250, Relaxed);
    for t in &h.table {
        t.store(0, Relaxed);
    }
    Some(h)
}

#[cfg(not(desktop))]
fn open_heap() -> Option<&'static Heap> {
    None
}

/// Where games look up the folder of their head tracking library (per user).
/// After a crash the entries keep pointing at Soundstage, which is harmless: TrackIR and
/// opentrack write their own each time they start.
#[cfg(desktop)]
mod registry {
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::System::Registry::*;

    const KEYS: [PCWSTR; 2] = [
        w!("Software\\NaturalPoint\\NATURALPOINT\\NPClient Location"),
        w!("Software\\Freetrack\\FreetrackClient"),
    ];

    pub struct Entry {
        key: PCWSTR,
        ours: String,
        before: Option<String>,
    }

    fn read(key: PCWSTR) -> Option<String> {
        let mut buf = [0u16; 1024];
        let mut bytes = std::mem::size_of_val(&buf) as u32;
        unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key,
                w!("Path"),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        }
        .ok()
        .ok()?;
        let len = (bytes as usize / 2).saturating_sub(1);
        Some(String::from_utf16_lossy(&buf[..len]))
    }

    fn write(key: PCWSTR, value: &str) {
        let v = HSTRING::from(value);
        let r = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key,
                w!("Path"),
                REG_SZ.0,
                Some(v.as_ptr().cast()),
                (v.len() as u32 + 1) * 2,
            )
        };
        if r.is_err() {
            crate::service::protocol::log(&format!("Game view: registry entry: {:?}", r));
        }
    }

    /// Points both entries at `folder`; `Entry::restore` undoes it.
    pub fn point_at(folder: &str) -> Vec<Entry> {
        KEYS.map(|key| {
            let before = read(key).filter(|v| v != folder);
            write(key, folder);
            Entry {
                key,
                ours: folder.into(),
                before,
            }
        })
        .into()
    }

    impl Entry {
        pub fn restore(self) {
            // Another tracker has taken over meanwhile: leave it alone.
            if read(self.key).as_ref() != Some(&self.ours) {
                return;
            }
            match self.before {
                Some(v) => write(self.key, &v),
                None => unsafe {
                    let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, self.key, w!("Path"));
                },
            }
        }
    }
}

#[cfg(not(desktop))]
mod registry {
    #[allow(dead_code)]
    pub struct Entry;
    pub fn point_at(_folder: &str) -> Vec<Entry> {
        Vec::new()
    }
    impl Entry {
        pub fn restore(self) {}
    }
}

/// Whether the window in front covers its whole screen, as a game does. A maximised window
/// with a title bar does not count: it covers the screen too when the taskbar hides itself.
/// shortcut: any full-screen program counts, also a video; list games by name if that bothers.
#[cfg(desktop)]
fn full_screen_in_front() -> bool {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect, IsZoomed, GWL_STYLE,
        WS_CAPTION,
    };
    unsafe {
        let window = GetForegroundWindow();
        if window.is_invalid() {
            return false;
        }
        // The desktop itself covers the screen.
        let mut class = [0u16; 32];
        let n = GetClassNameW(window, &mut class).max(0) as usize;
        if matches!(
            String::from_utf16_lossy(&class[..n]).as_str(),
            "Progman" | "WorkerW"
        ) {
            return false;
        }
        let style = GetWindowLongW(window, GWL_STYLE) as u32;
        if IsZoomed(window).as_bool() && style & WS_CAPTION.0 == WS_CAPTION.0 {
            return false;
        }
        let mut r = RECT::default();
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetWindowRect(window, &mut r).is_err()
            || !GetMonitorInfoW(
                MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST),
                &mut info,
            )
            .as_bool()
        {
            return false;
        }
        let m = info.rcMonitor;
        r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

/// Presses or releases a key by scan code, which is what games read.
#[cfg(desktop)]
fn send_key(key: Key, down: bool) {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    unsafe {
        let mut flags = KEYEVENTF_SCANCODE;
        if key.extended {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if !down {
            flags |= KEYEVENTF_KEYUP;
        }
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wScan: MapVirtualKeyW(key.vk as u32, MAPVK_VK_TO_VSC) as u16,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        };
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(not(desktop))]
fn full_screen_in_front() -> bool {
    false
}

#[cfg(not(desktop))]
fn send_key(key: Key, _down: bool) {
    let _ = (key.vk, key.extended);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        front: bool,
        keys: Vec<(u16, bool)>,
        views: Vec<[f64; 3]>,
        offered: bool,
    }
    impl Output for Fake {
        fn game_in_front(&self) -> bool {
            self.front
        }
        fn key(&mut self, key: Key, down: bool) {
            self.keys.push((key.vk, down));
        }
        fn offer(&mut self, on: bool) {
            self.offered = on;
        }
        fn view(&mut self, angles: [f64; 3]) {
            self.views.push(angles);
        }
    }

    fn state(args: Value) -> State {
        let mut s = State::default();
        s.config.apply_command(&args).unwrap();
        s
    }

    fn keys_state() -> State {
        state(
            json!({"enabled": true, "mode": "keys", "angle": 20, "leftKey": "Q", "rightKey": "Num6"}),
        )
    }

    const Q: u16 = b'Q' as u16;

    #[test]
    fn off_by_default_and_silent() {
        let (mut s, mut o) = (
            State::default(),
            Fake {
                front: true,
                ..Default::default()
            },
        );
        s.tick(Some((-90.0, 0.0, 0.0)), &mut o);
        assert!(o.keys.is_empty() && o.views.is_empty() && !o.offered);
    }

    #[test]
    fn keys_are_held_past_the_angle_and_released_on_the_way_back() {
        let (mut s, mut o) = (
            keys_state(),
            Fake {
                front: true,
                ..Default::default()
            },
        );
        for yaw in [-10.0, -19.0, -21.0, -25.0, -16.0, -13.0, 0.0] {
            s.tick(Some((yaw, 0.0, 0.0)), &mut o);
        }
        assert_eq!(o.keys, [(Q, true), (Q, false)]);
        // Straight from one side to the other: the first key goes up before the second is down.
        o.keys.clear();
        s.tick(Some((-30.0, 0.0, 0.0)), &mut o);
        s.tick(Some((30.0, 0.0, 0.0)), &mut o);
        assert_eq!(o.keys, [(Q, true), (Q, false), (0x66, true)]);
        assert!(o.views.is_empty() && !o.offered);
    }

    #[test]
    fn a_held_key_is_released_whenever_the_view_ends() {
        type Change = fn(&mut State, &mut Fake) -> Option<(f64, f64, f64)>;
        let away = Some((-30.0, 0.0, 0.0));
        let endings: [Change; 4] = [
            |_, o| {
                o.front = false; // switched to another window
                Some((-30.0, 0.0, 0.0))
            },
            |_, _| None, // tracking or audio stopped
            |s, _| {
                s.config.enabled = false;
                Some((-30.0, 0.0, 0.0))
            },
            |s, _| {
                s.config.mode = MODE_SMOOTH.into();
                Some((-30.0, 0.0, 0.0))
            },
        ];
        for end in endings {
            let (mut s, mut o) = (
                keys_state(),
                Fake {
                    front: true,
                    ..Default::default()
                },
            );
            s.tick(away, &mut o);
            let pose = end(&mut s, &mut o);
            s.tick(pose, &mut o);
            s.tick(pose, &mut o);
            assert_eq!(o.keys, [(Q, true), (Q, false)]);
        }
    }

    #[test]
    fn no_key_without_a_game_in_front_or_a_chosen_key() {
        let (mut s, mut o) = (keys_state(), Fake::default());
        s.tick(Some((-30.0, 0.0, 0.0)), &mut o);
        let mut unset = state(json!({"enabled": true, "mode": "keys"}));
        o.front = true;
        unset.tick(Some((-30.0, 0.0, 0.0)), &mut o);
        assert!(o.keys.is_empty());
    }

    #[test]
    fn smooth_view_gets_scaled_angles_then_straight_ahead_once() {
        let mut s = state(json!({"enabled": true, "gain": 3, "invertPitch": true}));
        let mut o = Fake::default();
        s.tick(None, &mut o);
        assert!(
            o.offered && o.views.is_empty(),
            "offered before a pose, for a game starting up"
        );
        s.tick(Some((-20.0, 5.0, 4.0)), &mut o);
        s.tick(Some((100.0, -80.0, 0.0)), &mut o);
        s.tick(None, &mut o);
        s.tick(None, &mut o);
        assert_eq!(o.views, [[-60.0, -15.0, 4.0], [180.0, 90.0, 0.0], [0.0; 3]]);
        s.config.enabled = false;
        s.tick(None, &mut o);
        assert!(!o.offered && o.keys.is_empty());
    }

    #[test]
    fn pose_is_written_in_freetrack_terms() {
        // SAFETY: all fields are atomic integers, for which zero is valid.
        let h: Heap = unsafe { std::mem::zeroed() };
        assert_eq!(std::mem::size_of::<Heap>(), 108);
        h.game_id.store(8114, Relaxed);
        write_pose(&h, [90.0, 45.0, -10.0]);
        let v = |i: usize| f32::from_bits(h.data[heap::POSE + i].load(Relaxed)).to_degrees();
        assert!((v(0) + 90.0).abs() < 1e-3 && (v(1) + 45.0).abs() < 1e-3);
        assert!((v(2) + 10.0).abs() < 1e-3);
        assert_eq!(h.game_id_echo.load(Relaxed), 8114);
        assert_eq!(h.data[heap::DATA_ID].load(Relaxed), 1);
    }

    #[test]
    fn settings_are_checked() {
        let mut c = GameViewConfig::default();
        for bad in [
            json!({"mode": "mouse"}),
            json!({"enabled": true, "leftKey": "Escape"}),
        ] {
            assert!(c.apply_command(&bad).is_err());
            assert_eq!(c, GameViewConfig::default());
        }
        c.apply_command(&json!({"gain": 99, "angle": 1, "leftKey": "Left"}))
            .unwrap();
        assert_eq!((c.gain, c.angle, c.left_key.as_str()), (5.0, 8.0, "Left"));
        c.apply_command(&json!({"leftKey": ""})).unwrap();
        assert_eq!(c.left_key, "");
        let edited: GameViewConfig =
            serde_json::from_value(json!({"Enabled": true, "Mode": "x", "RightKey": "F4"}))
                .unwrap();
        let s = edited.sanitized();
        assert_eq!((s.mode.as_str(), s.right_key.as_str()), (MODE_SMOOTH, ""));
    }
}

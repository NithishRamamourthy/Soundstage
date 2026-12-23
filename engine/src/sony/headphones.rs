//! What the control-channel messages mean: reading and changing the headphones' own
//! settings (noise cancelling, equalizer, speak-to-chat and so on).
//!
//! Message layouts follow the protocol tables published by the MIT-licensed
//! SonyHeadphonesClient project (see NOTICE.md), checked against a WH-1000XM6.

use super::link::{self, hex, SonyLink, SonyMessage, TYPE_COMMAND1};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NoiseMode {
    Off,
    #[default]
    NoiseCancelling,
    Ambient,
}

#[derive(Clone, Debug)]
pub struct SonySwitch {
    pub slot: u8, // 0xD1..0xD4
    pub name: Option<String>,
    pub on: Option<bool>,
}

/// Everything known about the headphones. None / -1 means "not reported".
#[derive(Clone, Debug)]
pub struct SonyState {
    pub model: Option<String>,
    pub firmware: Option<String>,
    pub battery: i32,
    pub charging: bool,
    pub codec: i32,
    pub noise_supported: bool,
    pub noise: NoiseMode,
    pub ambient_level: i32,
    pub focus_on_voice: bool,
    pub auto_ambient_supported: bool,
    pub auto_ambient: bool,
    pub ambient_sensitivity: i32,
    pub eq_supported: bool,
    pub eq_preset: i32,
    pub eq_bands: Vec<i32>,
    pub eq_centre: i32,
    pub speak_to_chat: Option<bool>,
    pub dsee: Option<bool>,
    pub auto_power_off: i32,
    pub auto_power_off_options: Vec<i32>,
    pub connection_priority: i32,
    pub pause_when_removed: Option<bool>,
    pub volume: i32,
    pub switches: Vec<SonySwitch>,
}

impl Default for SonyState {
    fn default() -> Self {
        SonyState {
            model: None,
            firmware: None,
            battery: -1,
            charging: false,
            codec: -1,
            noise_supported: false,
            noise: NoiseMode::NoiseCancelling,
            ambient_level: 10,
            focus_on_voice: false,
            auto_ambient_supported: false,
            auto_ambient: false,
            ambient_sensitivity: 0,
            eq_supported: false,
            eq_preset: 0,
            eq_bands: Vec::new(),
            eq_centre: 6,
            speak_to_chat: None,
            dsee: None,
            auto_power_off: -1,
            auto_power_off_options: Vec::new(),
            connection_priority: -1,
            pause_when_removed: None,
            volume: -1,
            switches: Vec::new(),
        }
    }
}

pub const EQ_PRESETS: [(i32, &str); 6] = [
    (0x00, "Off"),
    (0x30, "Heavy"),
    (0x31, "Clear"),
    (0x32, "Hard"),
    (0x33, "Soft"),
    (0xA0, "Custom"),
];
pub const EQ_CUSTOM: u8 = 0xA0;

struct Waiter {
    command: u8,
    sub: u8,
    any_sub: bool,
    reply: Mutex<Option<Vec<u8>>>,
    cv: Condvar,
}

#[derive(Default)]
struct Kinds {
    noise: u8,
    auto_power_off: u8,
    auto_power_off_last: u8,
    connection: u8,
    connection_known: bool,
    connection_probed: bool,
    volume: u8,
}

struct Shared {
    state: Mutex<SonyState>,
    kinds: Mutex<Kinds>,
    waiters: Mutex<Vec<Arc<Waiter>>>,
    changed: Box<dyn Fn() + Send + Sync>,
    trace: Box<dyn Fn(String) + Send + Sync>,
}

pub struct SonyHeadphones {
    link: SonyLink,
    shared: Arc<Shared>,
}

impl SonyHeadphones {
    /// Opens the control channel and reads every setting.
    pub fn connect(
        address: u64,
        changed: Box<dyn Fn() + Send + Sync>,
        disconnected: Box<dyn Fn() + Send + Sync>,
        trace: Box<dyn Fn(String) + Send + Sync>,
    ) -> Result<SonyHeadphones, String> {
        let shared = Arc::new(Shared {
            state: Mutex::new(SonyState::default()),
            kinds: Mutex::new(Kinds::default()),
            waiters: Mutex::new(Vec::new()),
            changed,
            trace,
        });
        let s2 = shared.clone();
        let link = link::open(
            address,
            link::SERVICE_V2,
            Box::new(move |m| on_message(&s2, m)),
            disconnected,
        )?;
        let hp = SonyHeadphones { link, shared };
        let info = hp
            .query(0x00, 0x00, 0x01, 1500, true)
            .or_else(|| hp.query(0x00, 0x00, 0x01, 1500, true));
        let Some(info) = info else {
            hp.link.close();
            return Err("The headphones did not answer on the control channel.".into());
        };
        if info.len() < 8 {
            hp.link.close();
            return Err(
                "This model uses an older control protocol that is not supported yet.".into(),
            );
        }
        hp.query(0x04, 0x01, 0x05, 1200, false); // model
        hp.query(0x04, 0x02, 0x05, 1200, false); // firmware
        hp.refresh();
        Ok(hp)
    }

    pub fn state(&self) -> SonyState {
        self.shared
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn kinds(&self) -> std::sync::MutexGuard<'_, Kinds> {
        self.shared.kinds.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Re-reads every setting from the headphones.
    pub fn refresh(&self) {
        self.q(0x22, 0x00, 0x23); // battery
        self.q(0x12, 0x02, 0x13); // codec

        // Noise control comes in several layouts; ask newest first and keep the one that
        // answers.
        let noise = self.kinds().noise;
        if noise == 0 {
            for kind in [0x19u8, 0x17, 0x15] {
                if let Some(r) = self.query(0x66, kind, 0x67, 500, false) {
                    if r.len() >= 7 {
                        self.kinds().noise = kind;
                        break;
                    }
                }
            }
        } else {
            self.q(0x66, noise, 0x67);
        }

        self.q(0x56, 0x00, 0x57); // equalizer
        self.q(0xF6, 0x0C, 0xF7); // speak-to-chat
        self.q(0xFA, 0x0C, 0xFB); // ... sensitivity and timeout
        self.query(0xF6, 0x01, 0xF7, 500, false); // pause when taken off
        self.q(0xE6, 0x01, 0xE7); // DSEE

        let apo = self.kinds().auto_power_off;
        let apo = if apo == 0 {
            let mut found = 0;
            for kind in [0x05u8, 0x04] {
                if self.query(0x26, kind, 0x27, 500, false).is_some() {
                    found = kind;
                    break;
                }
            }
            self.kinds().auto_power_off = found;
            found
        } else {
            self.q(0x26, apo, 0x27);
            apo
        };
        // Models differ in which choices they accept (the XM6 has only two), so ask.
        let need_options = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .auto_power_off_options
            .is_empty();
        if apo != 0 && need_options {
            self.query(0x20, apo, 0x21, 500, false);
        }

        let (probed, known, conn) = {
            let k = self.kinds();
            (k.connection_probed, k.connection_known, k.connection)
        };
        if !probed {
            self.kinds().connection_probed = true;
            for kind in [0x02u8, 0x05, 0x00] {
                if self.query(0xE6, kind, 0xE7, 500, false).is_some() {
                    let mut k = self.kinds();
                    k.connection = kind;
                    k.connection_known = true;
                    break;
                }
            }
        } else if known {
            self.q(0xE6, conn, 0xE7);
        }

        let vol = self.kinds().volume;
        if vol == 0 {
            for kind in [0x20u8, 0x30] {
                if self.query(0xA6, kind, 0xA7, 500, false).is_some() {
                    self.kinds().volume = kind;
                    break;
                }
            }
        } else {
            self.q(0xA6, vol, 0xA7);
        }

        // The device's own named switches (touch panel etc.).
        for slot in 0xD1u8..=0xD4 {
            let known = self
                .shared
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .switches
                .iter()
                .any(|s| s.slot == slot);
            if !known && self.query(0xD0, slot, 0xD1, 500, false).is_none() {
                continue;
            }
            self.query(0xD6, slot, 0xD7, 500, false);
        }
    }

    pub fn refresh_battery(&self) {
        self.q(0x22, 0x00, 0x23);
    }

    pub fn set_noise(
        &self,
        mode: NoiseMode,
        ambient_level: i32,
        focus_on_voice: bool,
        auto_ambient: bool,
    ) -> bool {
        let kind = self.kinds().noise;
        if kind == 0 {
            return false;
        }
        let sensitivity = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ambient_sensitivity as u8;
        let level = ambient_level.clamp(1, 20) as u8;
        let on = u8::from(mode != NoiseMode::Off);
        let asm = u8::from(mode == NoiseMode::Ambient);
        let voice = u8::from(focus_on_voice);
        if kind == 0x19 {
            self.send(&[
                0x68,
                kind,
                0x01,
                on,
                asm,
                voice,
                level,
                u8::from(auto_ambient),
                sensitivity,
            ])
        } else {
            self.send(&[0x68, kind, 0x01, on, asm, voice, level])
        }
    }

    pub fn set_eq_preset(&self, preset: i32) -> bool {
        self.send(&[0x58, 0x00, preset as u8, 0x00])
    }

    /// Sets the custom equalizer; values are raw steps, `eq_centre` is flat.
    pub fn set_eq_bands(&self, steps: &[i32]) -> bool {
        let mut p = vec![0x58, 0x00, EQ_CUSTOM, steps.len() as u8];
        p.extend(steps.iter().map(|&s| s.max(0) as u8));
        self.send(&p)
    }

    // On/off settings use 0 for on and 1 for off.
    pub fn set_speak_to_chat(&self, on: bool) -> bool {
        self.send(&[0xF8, 0x0C, u8::from(!on), 0x01])
    }
    pub fn set_pause_when_removed(&self, on: bool) -> bool {
        self.send(&[0xF8, 0x01, u8::from(!on)])
    }
    pub fn set_dsee(&self, on: bool) -> bool {
        self.send(&[0xE8, 0x01, u8::from(on)])
    }
    pub fn set_switch(&self, slot: u8, on: bool) -> bool {
        self.send(&[0xD8, slot, 0x00, u8::from(!on)])
    }

    pub fn set_auto_power_off(&self, code: i32) -> bool {
        let (kind, last) = {
            let k = self.kinds();
            (k.auto_power_off, k.auto_power_off_last)
        };
        if kind == 0 {
            return false;
        }
        let last = if code < 0x10 { code as u8 } else { last };
        self.send(&[0x28, kind, code as u8, last])
    }

    pub fn set_connection_priority(&self, priority: i32) -> bool {
        let (known, kind) = {
            let k = self.kinds();
            (k.connection_known, k.connection)
        };
        if !known {
            return false;
        }
        self.send(&[0xE8, kind, priority as u8])
    }

    pub fn set_volume(&self, volume: i32) -> bool {
        let kind = self.kinds().volume;
        if kind == 0 {
            return false;
        }
        self.send(&[0xA8, kind, volume.clamp(0, 30) as u8])
    }

    pub fn power_off(&self) -> bool {
        self.send(&[0x24, 0x03, 0x01])
    }

    fn send(&self, payload: &[u8]) -> bool {
        (self.shared.trace)(format!("-> {}", hex(payload)));
        self.link.send(TYPE_COMMAND1, payload)
    }

    fn q(&self, command: u8, sub: u8, reply: u8) {
        self.query(command, sub, reply, 1200, false);
    }

    fn query(
        &self,
        command: u8,
        sub: u8,
        reply_command: u8,
        timeout_ms: u64,
        any_sub: bool,
    ) -> Option<Vec<u8>> {
        if !self.link.is_open() {
            return None;
        }
        let w = Arc::new(Waiter {
            command: reply_command,
            sub,
            any_sub,
            reply: Mutex::new(None),
            cv: Condvar::new(),
        });
        self.shared
            .waiters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(w.clone());
        (self.shared.trace)(format!("-> {}", hex(&[command, sub])));
        self.link.send(TYPE_COMMAND1, &[command, sub]);
        let guard = w.reply.lock().unwrap_or_else(|e| e.into_inner());
        let (guard, _) =
            w.cv.wait_timeout_while(guard, Duration::from_millis(timeout_ms), |r| r.is_none())
                .unwrap_or_else(|e| e.into_inner());
        let reply = guard.clone();
        drop(guard);
        self.shared
            .waiters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|x| !Arc::ptr_eq(x, &w));
        reply
    }

    pub fn close(&self) {
        self.link.close();
    }
}

fn on_message(shared: &Shared, m: SonyMessage) {
    let p = m.payload;
    if p.is_empty() {
        return;
    }
    (shared.trace)(format!("<- {}", hex(&p)));
    if m.kind != TYPE_COMMAND1 {
        return;
    }
    let changed = {
        let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut k = shared.kinds.lock().unwrap_or_else(|e| e.into_inner());
        apply(&mut st, &mut k, &p)
    };
    {
        let waiters = shared.waiters.lock().unwrap_or_else(|e| e.into_inner());
        for w in waiters.iter() {
            let mut r = w.reply.lock().unwrap_or_else(|e| e.into_inner());
            if r.is_none() && w.command == p[0] && (w.any_sub || (p.len() > 1 && p[1] == w.sub)) {
                *r = Some(p.clone());
                w.cv.notify_all();
                break;
            }
        }
    }
    if changed {
        (shared.changed)();
    }
}

fn find_switch(st: &mut SonyState, slot: u8) -> Option<&mut SonySwitch> {
    st.switches.iter_mut().find(|s| s.slot == slot)
}

/// Replies (odd command) and notifications share layouts. Returns whether anything changed.
fn apply(st: &mut SonyState, k: &mut Kinds, p: &[u8]) -> bool {
    let sub = if p.len() > 1 { p[1] } else { 0 };
    match p[0] {
        0x05 => {
            // device info
            if p.len() < 3 || p.len() < 3 + p[2] as usize {
                return false;
            }
            let text = String::from_utf8_lossy(&p[3..3 + p[2] as usize]).to_string();
            match sub {
                0x01 => st.model = Some(text),
                0x02 => st.firmware = Some(text),
                _ => {}
            }
            true
        }
        0x23 | 0x25 => {
            if sub != 0x00 || p.len() < 4 {
                return false;
            }
            st.battery = p[2] as i32;
            st.charging = p[3] == 1;
            true
        }
        0x13 | 0x15 => {
            if sub != 0x02 || p.len() < 3 {
                return false;
            }
            st.codec = p[2] as i32;
            true
        }
        0x67 | 0x69 => {
            // noise control: status, on/off, mode, voice, level[, auto, sensitivity]
            if p.len() < 7 || !(sub == 0x19 || sub == 0x17 || sub == 0x15) {
                return false;
            }
            if k.noise != 0 && sub != k.noise {
                return false;
            }
            st.noise_supported = true;
            st.noise = if p[3] == 0 {
                NoiseMode::Off
            } else if p[4] == 1 {
                NoiseMode::Ambient
            } else {
                NoiseMode::NoiseCancelling
            };
            st.focus_on_voice = p[5] == 1;
            if (1..=20).contains(&p[6]) {
                st.ambient_level = p[6] as i32;
            }
            if sub == 0x19 && p.len() >= 9 {
                st.auto_ambient_supported = true;
                st.auto_ambient = p[7] == 1;
                st.ambient_sensitivity = p[8] as i32;
            }
            true
        }
        0x57 | 0x59 => {
            // equalizer: preset, band count, bands
            if sub != 0x00 || p.len() < 4 || p.len() < 4 + p[3] as usize {
                return false;
            }
            st.eq_supported = true;
            st.eq_preset = p[2] as i32;
            st.eq_bands = p[4..4 + p[3] as usize].iter().map(|&b| b as i32).collect();
            // Ten-band models use steps 0..12; the older five-band-plus-bass layout 0..20.
            st.eq_centre = if st.eq_bands.len() == 6 { 10 } else { 6 };
            true
        }
        0xF7 | 0xF9 => {
            if p.len() < 3 {
                return false;
            }
            match sub {
                0x0C => st.speak_to_chat = Some(p[2] == 0),
                0x01 => st.pause_when_removed = Some(p[2] == 0),
                _ => return false,
            }
            true
        }
        0xFB | 0xFD => sub == 0x0C && p.len() >= 4,
        0x21 => {
            if !(sub == 0x04 || sub == 0x05) || p.len() < 3 || p.len() < 3 + p[2] as usize {
                return false;
            }
            st.auto_power_off_options = p[3..3 + p[2] as usize].iter().map(|&b| b as i32).collect();
            true
        }
        0x27 | 0x29 => {
            if !(sub == 0x04 || sub == 0x05) || p.len() < 4 {
                return false;
            }
            st.auto_power_off = p[2] as i32;
            k.auto_power_off_last = p[3];
            true
        }
        0xE7 | 0xE9 => {
            if p.len() < 3 {
                return false;
            }
            match sub {
                0x01 => st.dsee = Some(p[2] == 1),
                0x00 | 0x02 | 0x05 => st.connection_priority = p[2] as i32,
                _ => return false,
            }
            true
        }
        0xA7 | 0xA9 => {
            if p.len() < 3 || !(sub == 0x20 || sub == 0x30) {
                return false;
            }
            st.volume = p[2] as i32;
            true
        }
        0xD1 => {
            // a named switch: type, string format, then a length-prefixed name
            if !(0xD1..=0xD4).contains(&sub) || p.len() < 5 || p[2] != 0x00 {
                return false;
            }
            let n = p[4] as usize;
            if p.len() < 5 + n {
                return false;
            }
            let name = String::from_utf8_lossy(&p[5..5 + n]).to_string();
            match find_switch(st, sub) {
                Some(s) => s.name = Some(name),
                None => st.switches.push(SonySwitch {
                    slot: sub,
                    name: Some(name),
                    on: None,
                }),
            }
            true
        }
        0xD7 | 0xD9 => {
            if p.len() < 4 || p[2] != 0x00 {
                return false;
            }
            match find_switch(st, sub) {
                Some(s) => {
                    s.on = Some(p[3] == 0);
                    true
                }
                None => false,
            }
        }
        _ => false,
    }
}

//! Turning speaker channels into two ears: the speaker layout, the head-pose source, the
//! two renderers (a mathematical head model and measured ear responses) and the tone match.

pub mod convolve;
pub mod fft;
pub mod fx;
pub mod handoff;
pub mod hrtf;
pub mod hrtf_library;
pub mod hrtf_set;
pub mod ir;
pub mod layouts;
pub mod music;
pub mod room;
pub mod sha256;
pub mod simple;
pub mod sofa;
pub mod timbre;

use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Supplies the head pose (degrees) for a moment in the audio stream; `dt` is the time
/// since the last call.
pub trait HeadProvider: Send + Sync {
    fn get_pose(&self, dt: f64) -> (f64, f64, f64);
}

/// A head that does not move; for tests.
#[derive(Default)]
pub struct FixedHead {
    pub yaw: f64,
}

impl HeadProvider for FixedHead {
    fn get_pose(&self, _dt: f64) -> (f64, f64, f64) {
        (self.yaw, 0.0, 0.0)
    }
}

/// Anything that turns interleaved speaker channels into interleaved stereo.
pub trait Renderer: Send {
    fn process(&mut self, input: &[f32], frames: usize, output: &mut [f32]);

    /// The delay the renderer itself adds right now, in samples at its rate: how long a
    /// sound from a speaker straight ahead takes to reach the nearer ear (fixed filter and
    /// delay-line offsets, plus any linear-phase correction). Cheap and allocation-free,
    /// so the audio thread can publish it after each block.
    fn latency_frames(&self) -> f64 {
        0.0
    }
}

/// Settings that can change while audio is running, read by the audio thread.
pub struct RenderSettings {
    room: AtomicU32,
    match_direct: AtomicBool,
    /// Speaker layout and ear profile changes for the running renderer (see layouts.rs).
    pub spatial: layouts::SpatialLive,
}

impl Default for RenderSettings {
    fn default() -> Self {
        RenderSettings {
            room: AtomicU32::new(0.15f32.to_bits()),
            match_direct: AtomicBool::new(true),
            spatial: layouts::SpatialLive::default(),
        }
    }
}

impl RenderSettings {
    pub fn with_room(room: f32) -> Self {
        let s = RenderSettings::default();
        s.set_room(room);
        s
    }
    /// Amount of room simulation, 0 (none) to 1.
    pub fn room(&self) -> f32 {
        f32::from_bits(self.room.load(Ordering::Relaxed))
    }
    pub fn set_room(&self, v: f32) {
        let v = if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
        self.room.store(v.to_bits(), Ordering::Relaxed);
    }
    /// Correct the spatial mix's tone and level to match plain playback.
    pub fn match_direct(&self) -> bool {
        self.match_direct.load(Ordering::Relaxed)
    }
    pub fn set_match_direct(&self, on: bool) {
        self.match_direct.store(on, Ordering::Relaxed);
    }
}

/// Where each input channel sits as a speaker in the room.
#[derive(Clone, Debug, Default)]
pub struct SpeakerLayout {
    /// Degrees, positive to the right.
    pub azimuth: Vec<f64>,
    /// Degrees, positive up.
    pub elevation: Vec<f64>,
    pub is_lfe: Vec<bool>,
    pub names: Vec<String>,
}

impl SpeakerLayout {
    pub fn count(&self) -> usize {
        self.azimuth.len()
    }

    pub fn single(azimuth: f64) -> Self {
        SpeakerLayout {
            azimuth: vec![azimuth],
            elevation: vec![0.0],
            is_lfe: vec![false],
            names: vec!["SRC".into()],
        }
    }

    /// Builds a layout from a Windows channel count and channel mask.
    pub fn from_mask(channels: usize, mut mask: u32) -> Self {
        if mask == 0 {
            mask = match channels {
                1 => 0x4,
                2 => 0x3,
                4 => 0x33,
                6 => 0x3F,
                8 => 0x63F,
                _ => 0,
            };
        }
        let has_side = mask & 0x600 != 0;
        let has_back = mask & 0x30 != 0;
        let mut l = SpeakerLayout {
            azimuth: vec![0.0; channels],
            elevation: vec![0.0; channels],
            is_lfe: vec![false; channels],
            names: vec![String::new(); channels],
        };
        let mut ch = 0;
        let mut bit = 0;
        while bit < 18 && ch < channels {
            let b = 1u32 << bit;
            bit += 1;
            if mask & b == 0 {
                continue;
            }
            let (az, el, lfe, name) = match b {
                0x1 => (-30.0, 0.0, false, "FL"),
                0x2 => (30.0, 0.0, false, "FR"),
                0x4 => (0.0, 0.0, false, "FC"),
                0x8 => (0.0, 0.0, true, "LFE"),
                0x10 => (if has_side { -150.0 } else { -110.0 }, 0.0, false, "BL"),
                0x20 => (if has_side { 150.0 } else { 110.0 }, 0.0, false, "BR"),
                0x40 => (-15.0, 0.0, false, "FLC"),
                0x80 => (15.0, 0.0, false, "FRC"),
                0x100 => (180.0, 0.0, false, "BC"),
                0x200 => (if has_back { -90.0 } else { -110.0 }, 0.0, false, "SL"),
                0x400 => (if has_back { 90.0 } else { 110.0 }, 0.0, false, "SR"),
                0x800 => (0.0, 90.0, false, "TC"),
                0x1000 => (-45.0, 45.0, false, "TFL"),
                0x2000 => (0.0, 45.0, false, "TFC"),
                0x4000 => (45.0, 45.0, false, "TFR"),
                0x8000 => (-135.0, 45.0, false, "TBL"),
                0x10000 => (180.0, 45.0, false, "TBC"),
                _ => (135.0, 45.0, false, "TBR"),
            };
            l.azimuth[ch] = az;
            l.elevation[ch] = el;
            l.is_lfe[ch] = lfe;
            l.names[ch] = name.to_string();
            ch += 1;
        }
        // Channels the mask does not describe play from the front.
        while ch < channels {
            l.names[ch] = format!("CH{}", ch);
            ch += 1;
        }
        l
    }

    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        for i in 0..self.count() {
            if self.is_lfe[i] {
                parts.push(self.names[i].clone());
            } else {
                parts.push(format!("{}({:.0})", self.names[i], self.azimuth[i]));
            }
        }
        parts.join(" ")
    }
}

/// Direction of a room-fixed source in the head's own frame (x right, y up, z forward).
/// Yaw is positive turning right, pitch positive looking up, roll positive tilting the
/// right ear down.
pub fn to_head_frame(az_deg: f64, el_deg: f64, yaw: f64, pitch: f64, roll: f64) -> (f64, f64, f64) {
    const D: f64 = PI / 180.0;
    let ce = (el_deg * D).cos();
    let (x, y, z) = (
        (az_deg * D).sin() * ce,
        (el_deg * D).sin(),
        (az_deg * D).cos() * ce,
    );

    let (c, s) = ((yaw * D).cos(), (yaw * D).sin());
    let (x1, y1, z1) = (c * x - s * z, y, s * x + c * z);

    let (c, s) = ((pitch * D).cos(), (pitch * D).sin());
    let (y2, z2) = (c * y1 - s * z1, s * y1 + c * z1);

    let (c, s) = ((roll * D).cos(), (roll * D).sin());
    (c * x1 - s * y2, s * x1 + c * y2, z2)
}

/// Transparent below 0.8, then eases smoothly toward full scale.
#[inline]
pub fn limit(v: f32) -> f32 {
    let a = v.abs();
    if a <= 0.8 {
        return v;
    }
    let y = 0.8 + 0.2 * ((a - 0.8) / 0.2).tanh();
    if v < 0.0 {
        -y
    } else {
        y
    }
}

/// Small deterministic random numbers for test signals (no dependency needed).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    /// Uniform in [0, 1).
    pub fn next_f64(&mut self) -> f64 {
        // xorshift64*
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        let v = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        (v >> 11) as f64 / (1u64 << 53) as f64
    }
    /// Uniform in [-1, 1).
    pub fn signed(&mut self) -> f64 {
        self.next_f64() * 2.0 - 1.0
    }
}

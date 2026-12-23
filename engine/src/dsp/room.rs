//! Room acoustics stage, applied to the binaural stereo after rendering: early reflections
//! from an image-source model of a shoebox room (first and second order, per ear with a
//! simple level and time difference) and a late reverb from an 8-line feedback delay
//! network (Hadamard mixing, Jot's per-line absorption filters for frequency-dependent
//! decay, RT60 control). Optionally an imported impulse response replaces both (see ir.rs).
//!
//! Presets: "Neutral" turns all room sound off. "Classic" (the default) leaves this stage
//! off and keeps the measured renderer's built-in light room, whose amount is the existing
//! `RoomPercent` setting, exactly as before. Every other preset (and an active impulse
//! response) uses this stage, and the built-in room amount must then be 0 so the two do
//! not stack: `builtin_room_amount` gives the value to hand to `RenderSettings::set_room`.
//!
//! Unlike the built-in room, these reflections are not re-rendered through the ear
//! responses for each direction and do not follow head turns; they are a stereo
//! post-process.

use crate::dsp::ir::IrEngine;
use serde::{Deserialize, Serialize};

pub const PRESETS: [&str; 9] = [
    "Neutral",
    "Classic",
    "Studio",
    "Living room",
    "Cinema",
    "Concert hall",
    "Small room",
    "Large room",
    "Custom",
];
pub const NEUTRAL: &str = "Neutral";
pub const CLASSIC: &str = "Classic";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct RoomConfig {
    pub preset: String,
    /// Length of the room in metres (3 to 40); width and height follow from it.
    pub size_m: f64,
    /// Level of the early reflections relative to the late reverb, dB (-24 to 6).
    pub early_level_db: f64,
    /// Weight of the denser second-order reflections, 0 to 1.
    pub reflection_intensity: f64,
    /// Late reverb decay time to -60 dB, seconds (0.1 to 8).
    pub rt60_s: f64,
    /// Wet/dry mix, 0 to 1 (equal-power).
    pub wet: f64,
    /// How much faster high frequencies decay in the late reverb, 0 to 1.
    pub damping: f64,
    /// Wall absorption for the early reflections, 0 (hard) to 1 (dead).
    pub absorption: f64,
    /// Spread of the reflections and reverb, 0 (centred) to 1 (wide).
    pub stereo_width: f64,
    /// Distance to the virtual speakers, metres (1 to 10): farther lowers the direct sound
    /// against the room, keeping the overall level.
    pub distance_m: f64,
    /// Use the imported impulse response instead of the modelled room.
    pub ir_enabled: bool,
    pub ir_path: Option<String>,
}

#[derive(Clone, Copy)]
struct Values {
    size: f64,
    er_db: f64,
    intensity: f64,
    rt60: f64,
    wet: f64,
    damping: f64,
    absorption: f64,
    width: f64,
    distance: f64,
}

/// Wet levels stay low so speech stays clear ("dialogue-safe").
fn preset_values(name: &str) -> Option<Values> {
    let v = |size, er_db, intensity, rt60, wet, damping, absorption, width, distance| Values {
        size,
        er_db,
        intensity,
        rt60,
        wet,
        damping,
        absorption,
        width,
        distance,
    };
    Some(match name {
        "Studio" => v(6.0, -3.0, 0.5, 0.30, 0.12, 0.5, 0.6, 0.8, 1.0),
        "Living room" => v(7.0, -2.0, 0.6, 0.50, 0.15, 0.6, 0.4, 0.9, 1.3),
        "Cinema" => v(22.0, -4.0, 0.5, 1.00, 0.18, 0.5, 0.45, 1.0, 1.5),
        "Concert hall" => v(35.0, -6.0, 0.6, 2.20, 0.25, 0.35, 0.2, 1.0, 2.0),
        "Small room" => v(4.0, -1.0, 0.7, 0.35, 0.14, 0.4, 0.3, 0.7, 1.0),
        "Large room" => v(14.0, -3.0, 0.6, 0.90, 0.18, 0.45, 0.3, 0.9, 1.5),
        _ => return None,
    })
}

impl Default for RoomConfig {
    fn default() -> Self {
        let mut c = RoomConfig {
            preset: CLASSIC.into(),
            size_m: 0.0,
            early_level_db: 0.0,
            reflection_intensity: 0.0,
            rt60_s: 0.0,
            wet: 0.0,
            damping: 0.0,
            absorption: 0.0,
            stereo_width: 0.0,
            distance_m: 0.0,
            ir_enabled: false,
            ir_path: None,
        };
        // parameters ready for when the user switches to "Custom"
        c.set_values(preset_values("Studio").unwrap_or(Values {
            size: 6.0,
            er_db: -3.0,
            intensity: 0.5,
            rt60: 0.3,
            wet: 0.12,
            damping: 0.5,
            absorption: 0.6,
            width: 0.8,
            distance: 1.0,
        }));
        c
    }
}

fn fin(v: f64, fallback: f64, lo: f64, hi: f64) -> f64 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback
    }
}

/// How the stage runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomMode {
    Off,
    Modelled,
    Ir,
}

impl RoomConfig {
    fn set_values(&mut self, v: Values) {
        self.size_m = v.size;
        self.early_level_db = v.er_db;
        self.reflection_intensity = v.intensity;
        self.rt60_s = v.rt60;
        self.wet = v.wet;
        self.damping = v.damping;
        self.absorption = v.absorption;
        self.stereo_width = v.width;
        self.distance_m = v.distance;
    }

    /// Selects a preset; modelled presets also load their parameters. Unknown names are
    /// refused.
    pub fn apply_preset(&mut self, name: &str) -> Result<(), String> {
        let Some(canon) = PRESETS.iter().find(|p| p.eq_ignore_ascii_case(name.trim())) else {
            return Err(format!("unknown room preset: {}", name));
        };
        if let Some(v) = preset_values(canon) {
            self.set_values(v);
        }
        self.preset = canon.to_string();
        Ok(())
    }

    pub fn sanitize(&mut self) {
        let d = RoomConfig::default();
        if !PRESETS.contains(&self.preset.as_str()) {
            self.preset = PRESETS
                .iter()
                .find(|p| p.eq_ignore_ascii_case(self.preset.trim()))
                .map(|p| p.to_string())
                .unwrap_or_else(|| CLASSIC.into());
        }
        self.size_m = fin(self.size_m, d.size_m, 3.0, 40.0);
        self.early_level_db = fin(self.early_level_db, d.early_level_db, -24.0, 6.0);
        self.reflection_intensity =
            fin(self.reflection_intensity, d.reflection_intensity, 0.0, 1.0);
        self.rt60_s = fin(self.rt60_s, d.rt60_s, 0.1, 8.0);
        self.wet = fin(self.wet, d.wet, 0.0, 1.0);
        self.damping = fin(self.damping, d.damping, 0.0, 1.0);
        self.absorption = fin(self.absorption, d.absorption, 0.0, 1.0);
        self.stereo_width = fin(self.stereo_width, d.stereo_width, 0.0, 1.0);
        self.distance_m = fin(self.distance_m, d.distance_m, 1.0, 10.0);
        if self
            .ir_path
            .as_deref()
            .map(|p| p.trim().is_empty())
            .unwrap_or(false)
        {
            self.ir_path = None;
        }
    }

    pub fn mode(&self, ir_loaded: bool) -> RoomMode {
        if self.ir_enabled && ir_loaded {
            RoomMode::Ir
        } else if self.preset == NEUTRAL || self.preset == CLASSIC {
            RoomMode::Off
        } else {
            RoomMode::Modelled
        }
    }

    /// Whether the renderer's built-in room should play.
    pub fn builtin_room_active(&self, ir_loaded: bool) -> bool {
        self.preset == CLASSIC && self.mode(ir_loaded) == RoomMode::Off
    }

    /// Equal-power mix with distance: the direct sound falls as 1/distance against the
    /// room, then both are scaled so the total power matches the plain mix.
    fn mix_gains(&self) -> (f32, f32) {
        let w = self.wet.clamp(0.0, 1.0) * std::f64::consts::FRAC_PI_2;
        let a = w.cos() / self.distance_m.max(1.0);
        let b = w.sin();
        let norm = 1.0 / (a * a + b * b).sqrt().max(1e-9);
        ((a * norm) as f32, (b * norm) as f32)
    }

    pub fn compile(&self, fs: f64, ir_loaded: bool, compare: bool) -> RoomParams {
        let mode = self.mode(ir_loaded);
        let mut structure = Structure::EMPTY;
        structure.mode = mode;
        let mut p = RoomParams {
            structure,
            order_gain: [0.0; 2],
            fdn_g: [0.0; LINES],
            fdn_b: [0.0; LINES],
            late_gain: 0.0,
            dry: 1.0,
            wet: 0.0,
            compare,
        };
        if mode == RoomMode::Off {
            return p;
        }
        let (dry, wet) = self.mix_gains();
        p.dry = dry;
        p.wet = wet;
        if mode == RoomMode::Ir {
            return p;
        }
        image_taps(
            &mut p.structure,
            fs,
            self.size_m,
            self.stereo_width,
            self.rt60_s,
        );
        let er = 10f64.powf(self.early_level_db / 20.0);
        let refl = (1.0 - self.absorption).max(0.0).sqrt();
        p.order_gain = [
            (er * refl) as f32,
            (er * refl * refl * self.reflection_intensity) as f32,
        ];
        // late reverb: per-line loop gain for the RT60, Jot's absorption filter for the
        // high-frequency decay ratio
        let alpha = 1.0 - 0.85 * self.damping; // RT60 at Nyquist / RT60 at DC
        let mut energy = 0.0;
        for i in 0..LINES {
            let len = p.structure.fdn_len[i] as f64;
            let g = 10f64.powf(-3.0 * len / (self.rt60_s * fs));
            let b = (std::f64::consts::LN_10 / 4.0 * g.log10() * (1.0 - 1.0 / (alpha * alpha)))
                .clamp(0.0, 0.99);
            p.fdn_g[i] = g;
            p.fdn_b[i] = b;
            energy += 1.0 / (1.0 - g * g);
        }
        // A unit impulse comes out of the network with about mean(E)/8 energy; scale to 1.
        p.late_gain = (1.0 / (energy / LINES as f64 / 8.0).sqrt()) as f32;
        p
    }
}

/// Amount (0 to 1) for the measured renderer's built-in room.
pub fn builtin_room_amount(room: &RoomConfig, room_percent: f64, ir_loaded: bool) -> f32 {
    if room.builtin_room_active(ir_loaded) {
        (room_percent.clamp(0.0, 100.0) / 100.0) as f32
    } else {
        0.0
    }
}

pub const LINES: usize = 8;
pub const TAPS: usize = 24;
const SPEED_OF_SOUND: f64 = 343.0;
const ITD_S: f64 = 0.00066;
const FDN_BASE_MS: [f64; LINES] = [29.0, 33.7, 37.9, 42.1, 46.3, 51.7, 57.1, 63.7];
const ER_MAX_S: f64 = 0.45;
const FDN_MAX_S: f64 = 0.2;
const FADE_S: f64 = 0.015;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tap {
    pub dl: u32,
    pub dr: u32,
    pub gl: f32,
    pub gr: f32,
    pub order: u8,
}

/// The parts that need the delay lines restarted when they change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Structure {
    pub mode: RoomMode,
    pub taps: [[Tap; TAPS]; 2],
    pub predelay: usize,
    pub fdn_len: [usize; LINES],
    pub late_width: f32,
}

impl Structure {
    const EMPTY: Structure = Structure {
        mode: RoomMode::Off,
        taps: [[Tap {
            dl: 0,
            dr: 0,
            gl: 0.0,
            gr: 0.0,
            order: 1,
        }; TAPS]; 2],
        predelay: 0,
        fdn_len: [1; LINES],
        late_width: 1.0,
    };
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoomParams {
    pub structure: Structure,
    /// Gain of first- and second-order reflections (level, absorption, intensity).
    pub order_gain: [f32; 2],
    pub fdn_g: [f64; LINES],
    pub fdn_b: [f64; LINES],
    pub late_gain: f32,
    pub dry: f32,
    pub wet: f32,
    /// A/B: play the dry signal while the room keeps running.
    pub compare: bool,
}

#[cfg(test)]
impl RoomParams {
    pub const OFF: RoomParams = RoomParams {
        structure: Structure::EMPTY,
        order_gain: [0.0; 2],
        fdn_g: [0.0; LINES],
        fdn_b: [0.0; LINES],
        late_gain: 0.0,
        dry: 1.0,
        wet: 0.0,
        compare: false,
    };
}

fn is_prime(n: usize) -> bool {
    if n < 2 {
        return false;
    }
    let mut d = 2;
    while d * d <= n {
        if n % d == 0 {
            return false;
        }
        d += 1;
    }
    true
}

fn next_prime(mut n: usize) -> usize {
    while !is_prime(n) {
        n += 1;
    }
    n
}

/// Fills the reflection taps and network lengths for a room of length `size` metres.
fn image_taps(s: &mut Structure, fs: f64, size: f64, width: f64, rt60: f64) {
    let dims = [size * 0.8, size, (size * 0.35).clamp(2.4, 15.0)]; // x right, y forward, z up
    let listener = [dims[0] * 0.5, dims[1] * 0.35, 1.2];
    let dist_src = (size * 0.25).clamp(1.0, 3.0);
    let er_cap = (ER_MAX_S * fs) as u32 - 2;
    let mut first_order_sum = 0.0f64;
    let mut first_order_n = 0.0f64;
    for (c, side) in [-1.0f64, 1.0].into_iter().enumerate() {
        let az = side * 30f64.to_radians();
        let src = [
            listener[0] + dist_src * az.sin(),
            listener[1] + dist_src * az.cos(),
            1.2,
        ];
        let direct = dist_src;
        let mut k = 0;
        // image coordinate along one axis for 0, 1 or 2 reflections (two variants each)
        let image = |axis: usize, order: usize, variant: usize| -> f64 {
            let (x, l) = (src[axis], dims[axis]);
            match (order, variant) {
                (0, _) => x,
                (1, 0) => -x,
                (1, _) => 2.0 * l - x,
                (_, 0) => x - 2.0 * l,
                _ => x + 2.0 * l,
            }
        };
        for ox in 0..=2usize {
            for oy in 0..=2usize {
                for oz in 0..=2usize {
                    let order = ox + oy + oz;
                    if order == 0 || order > 2 {
                        continue;
                    }
                    let vx = if ox == 0 { 1 } else { 2 };
                    let vy = if oy == 0 { 1 } else { 2 };
                    let vz = if oz == 0 { 1 } else { 2 };
                    for a in 0..vx {
                        for b in 0..vy {
                            for cz in 0..vz {
                                let p = [image(0, ox, a), image(1, oy, b), image(2, oz, cz)];
                                let v =
                                    [p[0] - listener[0], p[1] - listener[1], p[2] - listener[2]];
                                let dist = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                                let delay = (dist - direct).max(0.0) / SPEED_OF_SOUND;
                                let pan = (v[0].atan2(v[1]).sin() * width).clamp(-1.0, 1.0);
                                let g = direct / dist;
                                let dl = ((delay + pan.max(0.0) * ITD_S) * fs).round() as u32;
                                let dr = ((delay + (-pan).max(0.0) * ITD_S) * fs).round() as u32;
                                s.taps[c][k] = Tap {
                                    dl: dl.clamp(1, er_cap),
                                    dr: dr.clamp(1, er_cap),
                                    gl: (g * (1.0 - pan).sqrt()) as f32,
                                    gr: (g * (1.0 + pan).sqrt()) as f32,
                                    order: order as u8,
                                };
                                if order == 1 {
                                    first_order_sum += delay;
                                    first_order_n += 1.0;
                                }
                                k += 1;
                            }
                        }
                    }
                }
            }
        }
        debug_assert_eq!(k, TAPS);
    }
    // the late reverb starts around the first reflections
    s.predelay = ((first_order_sum / first_order_n.max(1.0)) * fs)
        .round()
        .clamp(fs * 0.001, fs * 0.08) as usize;
    // Line lengths grow with the room, but stay short enough against the decay time that
    // each pass loses at most about 5 dB (otherwise a short RT60 in a big room turns into
    // separate echoes). Quantised to quarter octaves so small RT60 moves keep the lines.
    let scale = (size / 12.0).min(rt60 * 1.3).clamp(0.3, 2.6);
    let scale = 2f64.powf((scale.log2() * 4.0).round() / 4.0);
    let fdn_cap = (FDN_MAX_S * fs) as usize - 2;
    let mut used = [0usize; LINES];
    for i in 0..LINES {
        let mut len = next_prime(((FDN_BASE_MS[i] * scale / 1000.0 * fs) as usize).max(17));
        while used[..i].contains(&len) {
            len = next_prime(len + 1);
        }
        used[i] = len.min(fdn_cap);
        s.fdn_len[i] = used[i];
    }
    s.late_width = width as f32;
}

#[inline]
fn hadamard8(x: &mut [f32; LINES]) {
    let mut h = 1;
    while h < LINES {
        let mut i = 0;
        while i < LINES {
            for j in i..i + h {
                let (a, b) = (x[j], x[j + h]);
                x[j] = a + b;
                x[j + h] = a - b;
            }
            i += 2 * h;
        }
        h *= 2;
    }
    let k = 1.0 / (LINES as f32).sqrt();
    for v in x.iter_mut() {
        *v *= k;
    }
}

const IN_SIGN: [f32; LINES] = [1.0, 1.0, -1.0, 1.0, 1.0, -1.0, -1.0, -1.0];
const OUT_L: [f32; LINES] = [1.0, -1.0, 1.0, 1.0, -1.0, 1.0, -1.0, -1.0];
const OUT_R: [f32; LINES] = [1.0, 1.0, -1.0, 1.0, -1.0, -1.0, 1.0, -1.0];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fade {
    Steady,
    Out,
    In,
}

/// The running room stage for one sample rate. All buffers are allocated in `new`.
pub struct RoomProc {
    fs: f64,
    er: [Vec<f32>; 2],
    er_mask: usize,
    er_w: usize,
    fdn: [Vec<f32>; LINES],
    fdn_mask: usize,
    fdn_w: usize,
    lp: [f32; LINES],
    applied: Structure,
    active: bool,
    fade: Fade,
    xf: f32,
    xf_step: f32,
    dry: f32,
    wet: f32,
    k: f32,
    ir: Option<Box<IrEngine>>,
    ir_next: Option<Box<IrEngine>>,
    /// An engine replaced here, waiting for the owner to hand it back for freeing.
    pub retired: Option<Box<IrEngine>>,
}

impl RoomProc {
    pub fn new(fs: f64) -> Self {
        let er_len = ((ER_MAX_S * fs) as usize + 2).next_power_of_two();
        let fdn_len = ((FDN_MAX_S * fs) as usize + 2).next_power_of_two();
        RoomProc {
            fs,
            er: [vec![0.0; er_len], vec![0.0; er_len]],
            er_mask: er_len - 1,
            er_w: 0,
            fdn: std::array::from_fn(|_| vec![0.0; fdn_len]),
            fdn_mask: fdn_len - 1,
            fdn_w: 0,
            lp: [0.0; LINES],
            applied: Structure::EMPTY,
            active: false,
            fade: Fade::Steady,
            xf: 1.0,
            xf_step: (1.0 / (FADE_S * fs)) as f32,
            dry: 1.0,
            wet: 0.0,
            k: (1.0 - (-1.0 / (0.02 * fs)).exp()) as f32,
            ir: None,
            ir_next: None,
            retired: None,
        }
    }

    /// Whether a new impulse response can be taken now (one is not already waiting).
    pub fn can_take_ir(&self) -> bool {
        self.ir_next.is_none() && self.retired.is_none()
    }

    pub fn take_ir(&mut self, e: Box<IrEngine>) {
        self.ir_next = Some(e);
    }

    /// Delay the stage adds right now, in samples.
    pub fn latency(&self) -> usize {
        if self.active && self.applied.mode == RoomMode::Ir {
            self.ir.as_ref().map(|e| e.latency()).unwrap_or(0)
        } else {
            0
        }
    }

    #[cfg(test)]
    pub fn is_active(&self) -> bool {
        self.active
    }

    fn clear(&mut self) {
        for b in self.er.iter_mut().chain(self.fdn.iter_mut()) {
            b.fill(0.0);
        }
        self.lp = [0.0; LINES];
        if let Some(e) = self.ir.as_mut() {
            e.reset();
        }
    }

    fn apply(&mut self, s: &Structure) {
        // the slot for a replaced engine must be free, so nothing is freed on this thread
        if self.retired.is_none() {
            if let Some(next) = self.ir_next.take() {
                if let Some(old) = self.ir.replace(next) {
                    self.retired = Some(old);
                }
            }
        }
        self.applied = *s;
        self.clear();
    }

    pub fn process(&mut self, p: &RoomParams, buf: &mut [f32], frames: usize) {
        let s = &p.structure;
        let want_on = s.mode != RoomMode::Off;
        // a new impulse response swaps in at once unless it is playing
        if self.ir_next.is_some()
            && (!self.active || self.applied.mode != RoomMode::Ir)
            && self.retired.is_none()
        {
            let next = self.ir_next.take();
            if let Some(old) = std::mem::replace(&mut self.ir, next) {
                self.retired = Some(old);
            }
            if let Some(e) = self.ir.as_mut() {
                e.reset();
            }
        }
        if !self.active {
            if !want_on {
                return;
            }
            self.apply(s);
            self.active = true;
            self.fade = Fade::Steady;
            self.xf = 1.0;
            self.dry = 1.0;
            self.wet = 0.0;
        } else if self.fade == Fade::Steady
            && want_on
            && (*s != self.applied || self.ir_next.is_some())
        {
            self.fade = Fade::Out;
        }
        let (dry_t, wet_t) = if !want_on || p.compare {
            (1.0, 0.0)
        } else {
            (p.dry, p.wet)
        };
        let k = self.k;
        for i in 0..frames {
            if self.fade == Fade::Out {
                self.xf -= self.xf_step;
                if self.xf <= 0.0 {
                    self.xf = 0.0;
                    if want_on && self.retired.is_none() {
                        self.apply(s);
                    }
                    self.fade = Fade::In;
                }
            } else if self.fade == Fade::In {
                self.xf += self.xf_step;
                if self.xf >= 1.0 {
                    self.xf = 1.0;
                    self.fade = Fade::Steady;
                }
            }
            self.dry += (dry_t - self.dry) * k;
            self.wet += (wet_t - self.wet) * k;
            let (l, r) = (buf[2 * i], buf[2 * i + 1]);
            let (dl, dr, wl, wr) = if self.applied.mode == RoomMode::Ir {
                match self.ir.as_mut() {
                    Some(e) => e.process_frame(l, r),
                    None => (l, r, 0.0, 0.0),
                }
            } else {
                let (wl, wr) = self.modelled(p, l, r);
                (l, r, wl, wr)
            };
            let g = self.wet * self.xf;
            buf[2 * i] = dl * self.dry + wl * g;
            buf[2 * i + 1] = dr * self.dry + wr * g;
        }
        for v in self.lp.iter_mut() {
            if v.abs() < 1e-20 {
                *v = 0.0;
            }
        }
        // switched off and faded out: stop running
        if !want_on && (self.dry - 1.0).abs() < 1e-4 && self.wet < 1e-4 {
            self.active = false;
            self.dry = 1.0;
            self.wet = 0.0;
        }
        let _ = self.fs;
    }

    #[inline]
    fn modelled(&mut self, p: &RoomParams, l: f32, r: f32) -> (f32, f32) {
        let s = &self.applied;
        let w = self.er_w;
        let m = self.er_mask;
        self.er[0][w] = l;
        self.er[1][w] = r;
        // early reflections, summed per order
        let mut acc = [[0f32; 2]; 2]; // [order-1][ear]
        for c in 0..2 {
            let line = &self.er[c];
            for t in &s.taps[c] {
                let o = (t.order - 1) as usize;
                acc[o][0] += line[(w.wrapping_sub(t.dl as usize)) & m] * t.gl;
                acc[o][1] += line[(w.wrapping_sub(t.dr as usize)) & m] * t.gr;
            }
        }
        let el = acc[0][0] * p.order_gain[0] + acc[1][0] * p.order_gain[1];
        let er = acc[0][1] * p.order_gain[0] + acc[1][1] * p.order_gain[1];
        // late reverb fed from the pre-delayed input
        let pl = self.er[0][(w.wrapping_sub(s.predelay)) & m];
        let pr = self.er[1][(w.wrapping_sub(s.predelay)) & m];
        self.er_w = (w + 1) & m;
        let fw = self.fdn_w;
        let fm = self.fdn_mask;
        let mut x = [0f32; LINES];
        for (i, xi) in x.iter_mut().enumerate() {
            let y = self.fdn[i][(fw.wrapping_sub(s.fdn_len[i])) & fm];
            let (g, b) = (p.fdn_g[i] as f32, p.fdn_b[i] as f32);
            self.lp[i] = g * (1.0 - b) * y + b * self.lp[i];
            *xi = self.lp[i];
        }
        let (mut ll, mut lr) = (0f32, 0f32);
        for i in 0..LINES {
            ll += OUT_L[i] * x[i];
            lr += OUT_R[i] * x[i];
        }
        let norm = p.late_gain / (LINES as f32).sqrt();
        ll *= norm;
        lr *= norm;
        hadamard8(&mut x);
        for i in 0..LINES {
            let input = if i % 2 == 0 { pl } else { pr };
            self.fdn[i][fw] = x[i] + 0.5 * IN_SIGN[i] * input;
        }
        self.fdn_w = (fw + 1) & fm;
        // narrow the late field toward the centre with less width
        let wd = s.late_width;
        let (late_l, late_r) = (
            0.5 * (1.0 + wd) * ll + 0.5 * (1.0 - wd) * lr,
            0.5 * (1.0 + wd) * lr + 0.5 * (1.0 - wd) * ll,
        );
        (el + late_l, er + late_r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modelled_cfg() -> RoomConfig {
        let mut c = RoomConfig::default();
        c.apply_preset("Concert hall").unwrap();
        c
    }

    #[test]
    fn classic_is_default_and_keeps_builtin_room() {
        let c = RoomConfig::default();
        assert_eq!(c.preset, "Classic");
        assert_eq!(c.mode(false), RoomMode::Off);
        assert_eq!(builtin_room_amount(&c, 15.0, false), 0.15);
        // an impulse response takes over from the built-in room
        let mut ir = c.clone();
        ir.ir_enabled = true;
        assert_eq!(ir.mode(true), RoomMode::Ir);
        assert_eq!(builtin_room_amount(&ir, 15.0, true), 0.0);
        assert_eq!(builtin_room_amount(&ir, 15.0, false), 0.15); // enabled but not loaded
        let mut n = c.clone();
        n.apply_preset("neutral").unwrap();
        assert_eq!(n.mode(false), RoomMode::Off);
        assert_eq!(builtin_room_amount(&n, 15.0, false), 0.0);
        assert_eq!(builtin_room_amount(&modelled_cfg(), 15.0, false), 0.0);
        assert!(c.clone().apply_preset("Bathroom").is_err());
    }

    #[test]
    fn presets_are_dialogue_safe() {
        for name in PRESETS {
            let mut c = RoomConfig::default();
            c.apply_preset(name).unwrap();
            assert!(c.wet <= 0.25, "{}", name);
            let before = c.clone();
            c.sanitize();
            assert_eq!(before, c, "{} preset values out of range", name);
        }
    }

    #[test]
    fn mix_keeps_power_and_distance_adds_room() {
        let mut c = modelled_cfg();
        c.distance_m = 1.0;
        let (d1, w1) = c.mix_gains();
        assert!(((d1 * d1 + w1 * w1) - 1.0).abs() < 1e-6);
        c.distance_m = 4.0;
        let (d4, w4) = c.mix_gains();
        assert!(((d4 * d4 + w4 * w4) - 1.0).abs() < 1e-6);
        assert!(w4 / d4 > w1 / d1);
    }

    #[test]
    fn taps_are_sane() {
        let fs = 48000.0;
        for size in [3.0, 12.0, 40.0] {
            let mut s = Structure::EMPTY;
            image_taps(&mut s, fs, size, 1.0, 2.0);
            for c in 0..2 {
                let n1 = s.taps[c].iter().filter(|t| t.order == 1).count();
                assert_eq!(n1, 6);
                for t in &s.taps[c] {
                    assert!(t.dl >= 1 && (t.dl as f64) < ER_MAX_S * fs);
                    assert!(t.gl.is_finite() && t.gl >= 0.0 && t.gl <= 1.5);
                }
            }
            // left source's reflections lean left overall
            let (sl, sr): (f32, f32) = s.taps[0]
                .iter()
                .fold((0.0, 0.0), |a, t| (a.0 + t.gl, a.1 + t.gr));
            assert!(sl > sr);
            let mut lens = s.fdn_len.to_vec();
            lens.sort();
            lens.dedup();
            assert_eq!(lens.len(), LINES);
            assert!(lens.iter().all(|l| is_prime(*l)));
        }
    }

    fn impulse_response(c: &RoomConfig, fs: f64, secs: f64, late_only: bool) -> Vec<f32> {
        let mut p = c.compile(fs, false, false);
        if late_only {
            p.order_gain = [0.0; 2];
        }
        p.dry = 0.0;
        p.wet = 1.0;
        let mut room = RoomProc::new(fs);
        // let the mix gains settle on silence first
        let mut warm = vec![0f32; 2 * 512];
        for _ in 0..40 {
            room.process(&p, &mut warm, 512);
        }
        let n = (secs * fs) as usize;
        let mut out = Vec::with_capacity(n);
        let mut buf = vec![0f32; 2 * 512];
        let mut first = true;
        while out.len() < n {
            buf.fill(0.0);
            if first {
                buf[0] = 1.0;
                first = false;
            }
            room.process(&p, &mut buf, 512);
            for i in 0..512 {
                out.push(buf[2 * i]);
            }
        }
        out
    }

    /// RT60 from Schroeder backward integration, fitted between -5 and -25 dB (T20 x 3).
    fn rt60_of(ir: &[f32], fs: f64) -> f64 {
        let mut edc = vec![0f64; ir.len()];
        let mut acc = 0.0;
        for i in (0..ir.len()).rev() {
            acc += (ir[i] as f64).powi(2);
            edc[i] = acc;
        }
        let db = |i: usize| 10.0 * (edc[i] / edc[0]).log10();
        let t5 = (0..ir.len()).find(|&i| db(i) <= -5.0).unwrap();
        let t25 = (0..ir.len()).find(|&i| db(i) <= -25.0).unwrap();
        3.0 * (t25 - t5) as f64 / fs
    }

    #[test]
    fn rt60_matches_setting() {
        let fs = 48000.0;
        for rt in [0.4, 1.0, 2.5] {
            let mut c = modelled_cfg();
            c.rt60_s = rt;
            c.damping = 0.0;
            let ir = impulse_response(&c, fs, rt * 2.0, true);
            let got = rt60_of(&ir, fs);
            println!("RT60 set {:.2} s, measured {:.3} s", rt, got);
            assert!((got / rt - 1.0).abs() < 0.10, "set {} measured {}", rt, got);
        }
    }

    #[test]
    fn fdn_is_stable_and_decays() {
        let fs = 48000.0;
        for name in ["Studio", "Concert hall", "Small room"] {
            let mut c = RoomConfig::default();
            c.apply_preset(name).unwrap();
            c.rt60_s = 8.0;
            c.damping = 1.0;
            let ir = impulse_response(&c, fs, 3.0, false);
            assert!(ir.iter().all(|v| v.is_finite()), "{}", name);
            let energy =
                |a: usize, b: usize| ir[a..b].iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
            let sec = fs as usize;
            assert!(energy(sec, 2 * sec) < energy(0, sec), "{}", name);
            assert!(energy(2 * sec, 3 * sec) < energy(sec, 2 * sec), "{}", name);
            // the late tail's energy is normalised to roughly unity
            let total = energy(0, ir.len());
            assert!(total > 0.05 && total < 20.0, "{}: {}", name, total);
        }
    }

    #[test]
    fn damping_shortens_the_highs() {
        let fs = 48000.0;
        let mut c = modelled_cfg();
        c.rt60_s = 2.0;
        c.damping = 1.0;
        let p = c.compile(fs, false, false);
        assert!(p.fdn_b.iter().all(|b| *b > 0.0 && *b < 1.0));
        c.damping = 0.0;
        let p = c.compile(fs, false, false);
        assert!(p.fdn_b.iter().all(|b| *b == 0.0));
    }

    #[test]
    fn off_is_bit_exact_and_compare_plays_dry() {
        let fs = 48000.0;
        let mut room = RoomProc::new(fs);
        let orig: Vec<f32> = (0..2048)
            .map(|i| ((i * 37 % 101) as f32 / 101.0) - 0.5)
            .collect();
        let mut buf = orig.clone();
        room.process(&RoomParams::OFF, &mut buf, 1024);
        assert_eq!(buf, orig);
        // compare mode: dry passes unchanged once the gains settle
        let c = modelled_cfg();
        let p = c.compile(fs, false, true);
        let mut room = RoomProc::new(fs);
        let mut last = Vec::new();
        for _ in 0..20 {
            buf = orig.clone();
            room.process(&p, &mut buf, 1024);
            last = buf.clone();
        }
        for (a, b) in last.iter().zip(orig.iter()) {
            assert!((a - b).abs() < 1e-4);
        }
        // switching off fades out and stops processing
        for _ in 0..20 {
            buf = orig.clone();
            room.process(&RoomParams::OFF, &mut buf, 1024);
        }
        assert!(!room.is_active());
        buf = orig.clone();
        room.process(&RoomParams::OFF, &mut buf, 1024);
        assert_eq!(buf, orig);
    }

    #[test]
    fn structure_change_fades_without_jumps() {
        let fs = 48000.0;
        let mut c = modelled_cfg();
        let p1 = c.compile(fs, false, false);
        c.size_m = 8.0;
        let p2 = c.compile(fs, false, false);
        assert_ne!(p1.structure, p2.structure);
        let mut room = RoomProc::new(fs);
        let mut rng = crate::dsp::Rng::new(3);
        let mut prev = 0f32;
        let mut max_step = 0f32;
        for k in 0..60 {
            let mut buf: Vec<f32> = (0..1024).map(|_| (rng.signed() * 0.01) as f32).collect();
            room.process(if k < 30 { &p1 } else { &p2 }, &mut buf, 512);
            for i in 0..512 {
                max_step = max_step.max((buf[2 * i] - prev).abs());
                prev = buf[2 * i];
            }
        }
        assert_eq!(room.applied, p2.structure);
        assert!(max_step < 0.1, "{}", max_step);
    }
}

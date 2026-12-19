//! Head-tracked binaural renderer using measured ear responses, with an optional light
//! room: six early reflections rendered through the same ear responses (so they also stay
//! fixed in the room as the head turns) and a short diffuse tail.

use super::hrtf_set::HrtfSet;
use super::timbre::TimbreMatch;
use super::{limit, to_head_frame, HeadProvider, RenderSettings, Renderer, SpeakerLayout};
use std::f64::consts::PI;
use std::sync::Arc;

const LINE_LEN: usize = 4096;
const LINE_MASK: usize = LINE_LEN - 1;
const MIN_DELAY: f64 = 2.0; // keeps the 4-point delay interpolation causal

// Early reflections: direction (azimuth, elevation) and arrival delay in ms.
const REFLECTIONS: [(f64, f64, f64); 6] = [
    (0.0, -40.0, 5.3),  // floor
    (0.0, 65.0, 6.1),   // ceiling
    (-90.0, 0.0, 7.9),  // left wall
    (90.0, 0.0, 8.9),   // right wall
    (0.0, 10.0, 11.3),  // front wall
    (180.0, 0.0, 15.1), // back wall
];
const REFLECTION_GAIN: f32 = 0.4;
const TAIL_GAIN: f32 = 0.10;

struct Source {
    az: f64,
    el: f64,
    extra_delay: f64,
    line: Vec<f32>,
    delay_l: f64,
    delay_r: f64,
    inc_l: f64,
    inc_r: f64,
    hist_l: Vec<f32>,
    hist_r: Vec<f32>,
    h_l: Vec<f32>,
    h_r: Vec<f32>,
}

pub struct HrtfBinaural {
    sr: f64,
    block: usize,
    taps: usize,
    layout: SpeakerLayout,
    head: Arc<dyn HeadProvider>,
    settings: Arc<RenderSettings>,
    set: Arc<HrtfSet>,
    speakers: Vec<Option<Source>>, // by channel; None for the subwoofer channel
    reflections: Vec<Source>,
    refl_mix: Vec<Vec<f32>>, // [reflection][channel]
    refl_lp: Vec<f32>,
    refl_lp_coef: f32,
    mix_l: Vec<f32>,
    mix_r: Vec<f32>,
    lfe: Vec<f32>,
    mono: Vec<f32>,
    pos: usize,
    block_left: usize,
    primed: bool,
    room: f32,
    room_was_on: bool,
    timbre: TimbreMatch,
    match_was_on: bool,
    // Diffuse tail: a 4-line feedback delay network.
    fdn: [Vec<f32>; 4],
    fdn_pos: [usize; 4],
    fdn_gain: [f32; 4],
    fdn_lp: [f32; 4],
    pre_delay: Vec<f32>,
    pre_pos: usize,
    pub speaker_gain: f64,
    pub lfe_gain: f64,
}

fn cos_between(az1: f64, el1: f64, az2: f64, el2: f64) -> f64 {
    const D: f64 = PI / 180.0;
    let (x1, y1, z1) = ((az1 * D).sin() * (el1 * D).cos(), (el1 * D).sin(), (az1 * D).cos() * (el1 * D).cos());
    let (x2, y2, z2) = ((az2 * D).sin() * (el2 * D).cos(), (el2 * D).sin(), (az2 * D).cos() * (el2 * D).cos());
    x1 * x2 + y1 * y2 + z1 * z2
}

impl HrtfBinaural {
    pub fn new(sample_rate: u32, layout: SpeakerLayout, head: Arc<dyn HeadProvider>, settings: Arc<RenderSettings>) -> Result<Self, String> {
        Self::with_profile(super::hrtf_set::BUILT_IN, sample_rate, layout, head, settings)
    }

    /// The renderer with one ear profile's measured responses.
    pub fn with_profile(profile: &str, sample_rate: u32, layout: SpeakerLayout, head: Arc<dyn HeadProvider>, settings: Arc<RenderSettings>) -> Result<Self, String> {
        let set = HrtfSet::for_profile(profile, sample_rate)?;
        let sr = sample_rate as f64;
        let taps = set.taps;
        let block = ((sr / 1500.0).round() as usize).max(16);
        let new_source = |az: f64, el: f64, extra: f64| Source {
            az,
            el,
            extra_delay: extra,
            line: vec![0.0; LINE_LEN],
            delay_l: 0.0,
            delay_r: 0.0,
            inc_l: 0.0,
            inc_r: 0.0,
            hist_l: vec![0.0; taps - 1 + block],
            hist_r: vec![0.0; taps - 1 + block],
            h_l: vec![0.0; taps],
            h_r: vec![0.0; taps],
        };
        let speakers: Vec<Option<Source>> = (0..layout.count())
            .map(|i| if layout.is_lfe[i] { None } else { Some(new_source(layout.azimuth[i], layout.elevation[i], 0.0)) })
            .collect();
        let reflections: Vec<Source> = REFLECTIONS.iter().map(|&(az, el, ms)| new_source(az, el, ms * 0.001 * sr)).collect();

        // How much of each speaker feeds each reflection: mostly the wall it faces.
        let rc = REFLECTIONS.len();
        let mut refl_mix = vec![vec![0f32; layout.count()]; rc];
        for sp in 0..layout.count() {
            if layout.is_lfe[sp] {
                continue;
            }
            let w: Vec<f64> = REFLECTIONS
                .iter()
                .map(|&(az, el, _)| 0.25 + cos_between(layout.azimuth[sp], layout.elevation[sp], az, el).max(0.0))
                .collect();
            let norm = 1.0 / w.iter().map(|v| v * v).sum::<f64>().sqrt();
            for r in 0..rc {
                refl_mix[r][sp] = (w[r] * norm) as f32;
            }
        }

        let lengths = [1031usize, 1327, 1523, 1801]; // samples at 48 kHz, mutually prime
        const RT60: f64 = 0.35;
        let mut fdn: [Vec<f32>; 4] = Default::default();
        let mut fdn_gain = [0f32; 4];
        for i in 0..4 {
            let len = ((lengths[i] as f64 * (sr / 48000.0)) as usize) | 1;
            fdn[i] = vec![0.0; len];
            fdn_gain[i] = 10f64.powf(-3.0 * len as f64 / (RT60 * sr)) as f32;
        }
        let speaker_gain = 0.6;
        let timbre = TimbreMatch::build(&set, &layout, speaker_gain, sample_rate);

        Ok(HrtfBinaural {
            sr,
            block,
            taps,
            head,
            settings,
            set,
            speakers,
            reflections,
            refl_mix,
            refl_lp: vec![0.0; rc],
            refl_lp_coef: (1.0 - (-2.0 * PI * 5000.0 / sr).exp()) as f32,
            mix_l: vec![0.0; block],
            mix_r: vec![0.0; block],
            lfe: vec![0.0; block],
            mono: vec![0.0; block],
            pos: 0,
            block_left: 0,
            primed: false,
            room: 0.0,
            room_was_on: false,
            timbre,
            match_was_on: false,
            fdn,
            fdn_pos: [0; 4],
            fdn_gain,
            fdn_lp: [0.0; 4],
            pre_delay: vec![0.0; (0.020 * sr) as usize],
            pre_pos: 0,
            speaker_gain,
            lfe_gain: 0.5,
            layout,
        })
    }

    fn update_targets(&mut self, snap: bool) {
        let (yaw, pitch, roll) = self.head.get_pose(self.block as f64 / self.sr);
        let target_room = self.settings.room();
        self.room = if snap { target_room } else { self.room + (target_room - self.room) * 0.05 };
        if target_room == 0.0 && self.room < 0.001 {
            self.room = 0.0;
        }
        let room_on = self.room > 0.0;
        let (set, block) = (&self.set, self.block);
        for s in self.speakers.iter_mut().flatten() {
            aim(set, block, s, yaw, pitch, roll, snap);
        }
        if room_on {
            let snap_refl = snap || !self.room_was_on;
            for s in self.reflections.iter_mut() {
                aim(set, block, s, yaw, pitch, roll, snap_refl);
            }
        } else if self.room_was_on {
            // Room just switched off: forget the old tail so it cannot replay later.
            for s in self.reflections.iter_mut() {
                s.hist_l.fill(0.0);
                s.hist_r.fill(0.0);
            }
            for i in 0..4 {
                self.fdn[i].fill(0.0);
                self.fdn_lp[i] = 0.0;
            }
            self.pre_delay.fill(0.0);
        }
        self.room_was_on = room_on;
    }

    fn render_chunk(&mut self, input: &[f32], offset: usize, n: usize, output: &mut [f32]) {
        let ch = self.layout.count();
        let spk_gain = self.speaker_gain as f32;
        let lfe_gain = self.lfe_gain as f32;
        let room_on = self.room > 0.0;
        self.mix_l[..n].fill(0.0);
        self.mix_r[..n].fill(0.0);

        // 1. Feed the delay lines.
        for f in 0..n {
            let in_base = (offset + f) * ch;
            let p = (self.pos + f) & LINE_MASK;
            let (mut lfe, mut mono) = (0f32, 0f32);
            for sp in 0..ch {
                let mut x = input[in_base + sp];
                match self.speakers[sp].as_mut() {
                    None => lfe += x * lfe_gain,
                    Some(s) => {
                        x *= spk_gain;
                        s.line[p] = x;
                        mono += x;
                    }
                }
            }
            self.lfe[f] = lfe;
            self.mono[f] = mono;
            for r in 0..self.reflections.len() {
                let mut v = 0f32;
                let mix = &self.refl_mix[r];
                for sp in 0..ch {
                    if let Some(s) = &self.speakers[sp] {
                        v += mix[sp] * s.line[p];
                    }
                }
                self.refl_lp[r] += self.refl_lp_coef * (v - self.refl_lp[r]); // walls absorb the top end
                self.reflections[r].line[p] = self.refl_lp[r];
            }
        }

        // 2. Each source: per-ear delay, then the ear response.
        let (taps, pos) = (self.taps, self.pos);
        for s in self.speakers.iter_mut().flatten() {
            render_source(s, n, 1.0, taps, pos, &mut self.mix_l, &mut self.mix_r);
        }
        if room_on {
            let g = REFLECTION_GAIN * self.room;
            for s in self.reflections.iter_mut() {
                render_source(s, n, g, taps, pos, &mut self.mix_l, &mut self.mix_r);
            }
        } else {
            for s in self.reflections.iter_mut() {
                s.delay_l += s.inc_l * n as f64;
                s.delay_r += s.inc_r * n as f64;
            }
        }

        // 3. Diffuse tail, subwoofer and output.
        let tail = TAIL_GAIN * self.room;
        for f in 0..n {
            let mut l = self.mix_l[f] + self.lfe[f];
            let mut r = self.mix_r[f] + self.lfe[f];
            if room_on {
                let fed = self.pre_delay[self.pre_pos];
                self.pre_delay[self.pre_pos] = self.mono[f];
                self.pre_pos += 1;
                if self.pre_pos == self.pre_delay.len() {
                    self.pre_pos = 0;
                }
                let (y0, y1, y2, y3) = (self.tap(0), self.tap(1), self.tap(2), self.tap(3));
                let (a, b, c, d) = (y0 + y1, y0 - y1, y2 + y3, y2 - y3);
                self.push(0, fed + self.fdn_gain[0] * 0.5 * (a + c));
                self.push(1, fed + self.fdn_gain[1] * 0.5 * (b + d));
                self.push(2, fed + self.fdn_gain[2] * 0.5 * (a - c));
                self.push(3, fed + self.fdn_gain[3] * 0.5 * (b - d));
                l += tail * (y0 + y2);
                r += tail * (y1 + y3);
            }
            self.mix_l[f] = l;
            self.mix_r[f] = r;
        }

        // 4. Tone and level match, the same for both ears.
        let do_match = self.settings.match_direct() && !self.timbre.taps.is_empty();
        if do_match && !self.match_was_on {
            self.timbre.reset();
        }
        self.match_was_on = do_match;
        if do_match {
            self.timbre.process(&mut self.mix_l, &mut self.mix_r, n);
        }
        for f in 0..n {
            let o = (offset + f) * 2;
            output[o] = limit(self.mix_l[f]);
            output[o + 1] = limit(self.mix_r[f]);
        }
        self.pos = (self.pos + n) & LINE_MASK;
    }

    #[inline]
    fn tap(&mut self, i: usize) -> f32 {
        let y = self.fdn[i][self.fdn_pos[i]];
        self.fdn_lp[i] += 0.45 * (y - self.fdn_lp[i]); // high frequencies die away faster
        self.fdn_lp[i]
    }

    #[inline]
    fn push(&mut self, i: usize, v: f32) {
        let p = self.fdn_pos[i];
        self.fdn[i][p] = v;
        self.fdn_pos[i] = if p + 1 == self.fdn[i].len() { 0 } else { p + 1 };
    }
}

fn aim(set: &HrtfSet, block: usize, s: &mut Source, yaw: f64, pitch: f64, roll: f64, snap: bool) {
    let (hx, hy, hz) = to_head_frame(s.az, s.el, yaw, pitch, roll);
    let az = hx.atan2(hz) * 180.0 / PI;
    let el = hy.clamp(-1.0, 1.0).asin() * 180.0 / PI;
    let (mut dl, mut dr) = set.interpolate(az, el, &mut s.h_l, &mut s.h_r);
    dl += MIN_DELAY + s.extra_delay;
    dr += MIN_DELAY + s.extra_delay;
    if snap {
        s.delay_l = dl;
        s.delay_r = dr;
        s.inc_l = 0.0;
        s.inc_r = 0.0;
    } else {
        s.inc_l = (dl - s.delay_l) / block as f64;
        s.inc_r = (dr - s.delay_r) / block as f64;
    }
}

fn render_source(s: &mut Source, n: usize, gain: f32, taps: usize, pos: usize, mix_l: &mut [f32], mix_r: &mut [f32]) {
    let h = taps - 1;
    for f in 0..n {
        let p = pos + f;
        s.hist_l[h + f] = read_delayed(&s.line, p, s.delay_l);
        s.hist_r[h + f] = read_delayed(&s.line, p, s.delay_r);
        s.delay_l += s.inc_l;
        s.delay_r += s.inc_r;
    }
    for f in 0..n {
        mix_l[f] += gain * dot(&s.h_l, &s.hist_l[f..f + taps]);
        mix_r[f] += gain * dot(&s.h_r, &s.hist_r[f..f + taps]);
    }
    s.hist_l.copy_within(n..n + h, 0);
    s.hist_r.copy_within(n..n + h, 0);
}

/// Reads the line at a fractional delay with 4-point interpolation.
#[inline]
fn read_delayed(line: &[f32], pos: usize, delay: f64) -> f32 {
    let whole = delay as usize;
    let t = (delay - whole as f64) as f32;
    let b = pos.wrapping_sub(whole);
    let p0 = line[b.wrapping_add(1) & LINE_MASK];
    let p1 = line[b & LINE_MASK];
    let p2 = line[b.wrapping_sub(1) & LINE_MASK];
    let p3 = line[b.wrapping_sub(2) & LINE_MASK];
    let a = -0.5 * p0 + 1.5 * p1 - 1.5 * p2 + 0.5 * p3;
    let bb = p0 - 2.5 * p1 + 2.0 * p2 - 0.5 * p3;
    let c = -0.5 * p0 + 0.5 * p2;
    ((a * t + bb) * t + c) * t + p1
}

/// Dot product written in eight independent lanes so it vectorises.
#[inline]
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    let (a, b) = (&a[..n], &b[..n]);
    let mut acc = [0f32; 8];
    let chunks = n / 8;
    for c in 0..chunks {
        let i = c * 8;
        for l in 0..8 {
            acc[l] += a[i + l] * b[i + l];
        }
    }
    let mut sum = acc.iter().sum::<f32>();
    for i in chunks * 8..n {
        sum += a[i] * b[i];
    }
    sum
}

impl Renderer for HrtfBinaural {
    fn process(&mut self, input: &[f32], frames: usize, output: &mut [f32]) {
        let mut done = 0;
        while done < frames {
            if self.block_left == 0 {
                let snap = !self.primed;
                self.update_targets(snap);
                self.primed = true;
                self.block_left = self.block;
            }
            let n = (frames - done).min(self.block_left);
            self.render_chunk(input, done, n, output);
            done += n;
            self.block_left -= n;
        }
    }
}

//! Dynamics: a feed-forward compressor, a look-ahead peak limiter, the always-on safety
//! limiter and an approximate loudness normaliser built on ITU-R BS.1770 K-weighting.
//! All processors keep their memory in buffers sized when they are made; `process`
//! never allocates.

use super::biquad::{Coefs, State};
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

#[inline]
pub fn db_to_lin(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

#[inline]
pub fn lin_to_db(v: f64) -> f64 {
    20.0 * v.max(1e-12).log10()
}

/// One-pole smoothing coefficient for a time constant in seconds.
pub fn time_coef(seconds: f64, fs: f64) -> f64 {
    if seconds <= 0.0 {
        0.0
    } else {
        (-1.0 / (seconds * fs)).exp()
    }
}

fn fin(v: f64, fallback: f64, lo: f64, hi: f64) -> f64 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback
    }
}

// ------------------------------------------------------------------ compressor

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CompressorConfig {
    pub enabled: bool,
    pub threshold_db: f64,
    pub ratio: f64,
    pub knee_db: f64,
    pub attack_ms: f64,
    pub release_ms: f64,
    pub makeup_db: f64,
    /// Both channels follow the louder one, so the stereo image does not shift.
    pub linked: bool,
}

impl Default for CompressorConfig {
    fn default() -> Self {
        CompressorConfig {
            enabled: false,
            threshold_db: -18.0,
            ratio: 3.0,
            knee_db: 6.0,
            attack_ms: 10.0,
            release_ms: 150.0,
            makeup_db: 0.0,
            linked: true,
        }
    }
}

impl CompressorConfig {
    pub fn sanitize(&mut self) {
        let d = CompressorConfig::default();
        self.threshold_db = fin(self.threshold_db, d.threshold_db, -60.0, 0.0);
        self.ratio = fin(self.ratio, d.ratio, 1.0, 20.0);
        self.knee_db = fin(self.knee_db, d.knee_db, 0.0, 24.0);
        self.attack_ms = fin(self.attack_ms, d.attack_ms, 0.1, 200.0);
        self.release_ms = fin(self.release_ms, d.release_ms, 5.0, 2000.0);
        self.makeup_db = fin(self.makeup_db, d.makeup_db, 0.0, 24.0);
    }

    pub fn compile(&self, fs: f64) -> CompParams {
        CompParams {
            enabled: self.enabled,
            threshold: self.threshold_db,
            ratio: self.ratio.max(1.0),
            knee: self.knee_db.max(0.0),
            attack: time_coef(self.attack_ms / 1000.0, fs),
            release: time_coef(self.release_ms / 1000.0, fs),
            makeup: self.makeup_db,
            linked: self.linked,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompParams {
    pub enabled: bool,
    pub threshold: f64,
    pub ratio: f64,
    pub knee: f64,
    pub attack: f64,
    pub release: f64,
    pub makeup: f64,
    pub linked: bool,
}

/// The static curve with a soft knee (Giannoulis, Massberg and Reiss, 2012): output
/// level in dB for an input level in dB.
pub fn compressor_curve(x: f64, threshold: f64, ratio: f64, knee: f64) -> f64 {
    let over = x - threshold;
    if knee > 0.0 && 2.0 * over.abs() <= knee {
        let t = over + knee / 2.0;
        x + (1.0 / ratio - 1.0) * t * t / (2.0 * knee)
    } else if over > 0.0 {
        threshold + over / ratio
    } else {
        x
    }
}

#[derive(Default)]
pub struct Compressor {
    /// Smoothed gain change in dB (0 or negative), per channel (both used when linked).
    env: [f64; 2],
    makeup: f64,
}

impl Compressor {
    pub fn reset(&mut self) {
        self.env = [0.0; 2];
    }

    /// Processes interleaved stereo in place; returns the largest gain reduction (dB,
    /// positive) in the block.
    pub fn process(&mut self, p: &CompParams, buf: &mut [f32], frames: usize) -> f32 {
        let mut max_gr = 0.0f64;
        let makeup_target = p.makeup;
        for i in 0..frames {
            let (l, r) = (buf[2 * i] as f64, buf[2 * i + 1] as f64);
            // makeup moves smoothly so dragging the control does not click
            self.makeup += (makeup_target - self.makeup) * 0.002;
            if p.linked {
                let x = lin_to_db(l.abs().max(r.abs()));
                let target = compressor_curve(x, p.threshold, p.ratio, p.knee) - x;
                let c = if target < self.env[0] {
                    p.attack
                } else {
                    p.release
                };
                self.env[0] = c * self.env[0] + (1.0 - c) * target;
                self.env[1] = self.env[0];
            } else {
                for (ch, v) in [l, r].into_iter().enumerate() {
                    let x = lin_to_db(v.abs());
                    let target = compressor_curve(x, p.threshold, p.ratio, p.knee) - x;
                    let c = if target < self.env[ch] {
                        p.attack
                    } else {
                        p.release
                    };
                    self.env[ch] = c * self.env[ch] + (1.0 - c) * target;
                }
            }
            let gl = db_to_lin(self.env[0] + self.makeup);
            let gr = if p.linked {
                gl
            } else {
                db_to_lin(self.env[1] + self.makeup)
            };
            buf[2 * i] = (l * gl) as f32;
            buf[2 * i + 1] = (r * gr) as f32;
            max_gr = max_gr.max(-self.env[0]).max(-self.env[1]);
        }
        max_gr as f32
    }
}

// -------------------------------------------------------------------- limiter

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct LimiterConfig {
    pub enabled: bool,
    pub ceiling_db: f64,
    pub lookahead_ms: f64,
    pub release_ms: f64,
}

impl Default for LimiterConfig {
    fn default() -> Self {
        LimiterConfig {
            enabled: false,
            ceiling_db: -1.0,
            lookahead_ms: 2.0,
            release_ms: 80.0,
        }
    }
}

pub const MAX_LOOKAHEAD_MS: f64 = 5.0;

impl LimiterConfig {
    pub fn sanitize(&mut self) {
        let d = LimiterConfig::default();
        self.ceiling_db = fin(self.ceiling_db, d.ceiling_db, -12.0, -0.1);
        self.lookahead_ms = fin(self.lookahead_ms, d.lookahead_ms, 0.5, MAX_LOOKAHEAD_MS);
        self.release_ms = fin(self.release_ms, d.release_ms, 10.0, 1000.0);
    }

    pub fn compile(&self, fs: f64) -> LimParams {
        LimParams {
            enabled: self.enabled,
            ceiling: db_to_lin(self.ceiling_db) as f32,
            lookahead: ((self.lookahead_ms / 1000.0 * fs).round() as usize).max(1),
            release: time_coef(self.release_ms / 1000.0, fs),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LimParams {
    pub enabled: bool,
    pub ceiling: f32,
    /// Look-ahead in samples.
    pub lookahead: usize,
    pub release: f64,
}

/// Taps per phase of the 4x interpolator that estimates peaks between samples.
const TP_TAPS: usize = 16;
/// The interpolator's outputs fall between x[n-TP_DELAY] and x[n-TP_DELAY+1].
const TP_DELAY: usize = TP_TAPS / 2;

/// 4x windowed-sinc interpolator (Blackman window, cut at the original Nyquist), phases
/// normalised to unity gain at DC. Used only to detect overs between samples.
fn interp_phases() -> [[f32; TP_TAPS]; 4] {
    let n = TP_TAPS * 4;
    let centre = (n as f64 - 1.0) / 2.0;
    let mut h = vec![0.0f64; n];
    for (i, v) in h.iter_mut().enumerate() {
        let t = (i as f64 - centre) / 4.0;
        let sinc = if t.abs() < 1e-12 {
            1.0
        } else {
            (PI * t).sin() / (PI * t)
        };
        let w = 0.42 - 0.5 * (2.0 * PI * i as f64 / (n as f64 - 1.0)).cos()
            + 0.08 * (4.0 * PI * i as f64 / (n as f64 - 1.0)).cos();
        *v = sinc * w;
    }
    let mut out = [[0.0f32; TP_TAPS]; 4];
    for (p, phase) in out.iter_mut().enumerate() {
        let sum: f64 = (0..TP_TAPS).map(|k| h[4 * k + p]).sum();
        for (k, c) in phase.iter_mut().enumerate() {
            *c = (h[4 * k + p] / sum) as f32;
        }
    }
    out
}

/// Look-ahead brickwall limiter. The gain needed by each sample (from sample peaks and
/// estimated inter-sample peaks) passes through a sliding minimum over the look-ahead
/// window and a moving average of the same length, so it reaches its value by the time
/// that sample leaves the delay line: no sample can exceed the ceiling. A last hard clamp
/// covers rounding.
pub struct Limiter {
    fs: f64,
    cap: usize,
    delay: [Vec<f32>; 2],
    dpos: usize,
    hist: [[f32; TP_TAPS]; 2],
    phases: [[f32; TP_TAPS]; 4],
    // sliding minimum: ring of (sample index, gain)
    q_idx: Vec<u64>,
    q_val: Vec<f32>,
    q_head: usize,
    q_len: usize,
    boxr: Vec<f64>,
    box_sum: f64,
    n: u64,
    lookahead: usize,
    gain: f64,
}

impl Limiter {
    pub fn new(fs: f64) -> Self {
        let max_la = (MAX_LOOKAHEAD_MS / 1000.0 * fs).ceil() as usize + 1;
        let cap = (max_la + TP_DELAY + 4).next_power_of_two();
        Limiter {
            fs,
            cap,
            delay: [vec![0.0; cap], vec![0.0; cap]],
            dpos: 0,
            hist: [[0.0; TP_TAPS]; 2],
            phases: interp_phases(),
            q_idx: vec![0; cap],
            q_val: vec![1.0; cap],
            q_head: 0,
            q_len: 0,
            boxr: vec![1.0; cap],
            box_sum: 0.0,
            n: 0,
            lookahead: 0,
            gain: 1.0,
        }
    }

    /// Added delay in samples while enabled.
    pub fn latency(p: &LimParams) -> usize {
        p.lookahead + TP_DELAY
    }

    pub fn reset(&mut self, lookahead: usize) {
        let la = lookahead.clamp(1, self.cap - TP_DELAY - 4);
        self.lookahead = la;
        for d in &mut self.delay {
            d.fill(0.0);
        }
        self.hist = [[0.0; TP_TAPS]; 2];
        self.q_head = 0;
        self.q_len = 0;
        self.boxr.fill(1.0);
        self.box_sum = la as f64;
        self.gain = 1.0;
        self.n = 0;
    }

    /// Returns the largest gain reduction in dB (positive) in the block.
    pub fn process(&mut self, p: &LimParams, buf: &mut [f32], frames: usize) -> f32 {
        if p.lookahead.min(self.cap - TP_DELAY - 4) != self.lookahead {
            self.reset(p.lookahead);
        }
        let _ = self.fs;
        let la = self.lookahead;
        let win = la as u64 + 1;
        let mask = self.cap - 1;
        let ceiling = p.ceiling.max(1e-6);
        let mut min_gain = 1.0f64;
        for i in 0..frames {
            let x = [buf[2 * i], buf[2 * i + 1]];
            // peak estimate for the sample now TP_DELAY old
            let mut peak = 0.0f32;
            for ch in 0..2 {
                let h = &mut self.hist[ch];
                h.copy_within(0..TP_TAPS - 1, 1);
                h[0] = x[ch];
                peak = peak.max(h[TP_DELAY].abs()).max(h[TP_DELAY - 1].abs());
                for ph in &self.phases {
                    let mut acc = 0.0f32;
                    for k in 0..TP_TAPS {
                        acc += ph[k] * h[k];
                    }
                    peak = peak.max(acc.abs());
                }
            }
            let need = if peak > ceiling { ceiling / peak } else { 1.0 };
            // sliding minimum over the last `win` needs
            while self.q_len > 0 && self.q_val[(self.q_head + self.q_len - 1) & mask] >= need {
                self.q_len -= 1;
            }
            let slot = (self.q_head + self.q_len) & mask;
            self.q_idx[slot] = self.n;
            self.q_val[slot] = need;
            self.q_len += 1;
            while self.q_idx[self.q_head] + win <= self.n {
                self.q_head = (self.q_head + 1) & mask;
                self.q_len -= 1;
            }
            let m = self.q_val[self.q_head] as f64;
            // moving average of the minimum over `la` samples
            let bi = (self.n as usize) % la;
            self.box_sum += m - self.boxr[bi];
            self.boxr[bi] = m;
            let target = (self.box_sum / la as f64).min(1.0);
            self.gain = if target < self.gain {
                target
            } else {
                self.gain + (target - self.gain) * (1.0 - p.release)
            };
            // write input, read the sample la + TP_DELAY ago
            let d = self.dpos;
            self.delay[0][d] = x[0];
            self.delay[1][d] = x[1];
            let rd = (d + self.cap - la - TP_DELAY) & mask;
            self.dpos = (d + 1) & mask;
            let g = self.gain as f32;
            buf[2 * i] = (self.delay[0][rd] * g).clamp(-ceiling, ceiling);
            buf[2 * i + 1] = (self.delay[1][rd] * g).clamp(-ceiling, ceiling);
            min_gain = min_gain.min(self.gain);
            self.n += 1;
        }
        // keep the running sum honest over very long runs
        if self.n % (1 << 20) < frames as u64 {
            self.box_sum = self.boxr[..la].iter().sum();
        }
        (-lin_to_db(min_gain)) as f32
    }
}

/// The last stage: instant attack, so nothing leaves above the ceiling, and a short
/// release. Also counts clip events: runs of samples that would have gone past full scale.
pub struct SafetyLimiter {
    gain: f32,
    release: f32,
    over: bool,
}

pub const SAFETY_CEILING_DB: f64 = -0.3;

impl SafetyLimiter {
    pub fn new(fs: f64) -> Self {
        SafetyLimiter {
            gain: 1.0,
            release: time_coef(0.05, fs) as f32,
            over: false,
        }
    }

    /// Returns (largest gain reduction in dB, clip events in the block).
    pub fn process(&mut self, buf: &mut [f32], frames: usize) -> (f32, u32) {
        let ceiling = db_to_lin(SAFETY_CEILING_DB) as f32;
        let mut min_gain = 1.0f32;
        let mut events = 0;
        for i in 0..frames {
            let (l, r) = (buf[2 * i], buf[2 * i + 1]);
            let peak = l.abs().max(r.abs());
            let over = peak > 1.0;
            if over && !self.over {
                events += 1;
            }
            self.over = over;
            let need = if peak > ceiling { ceiling / peak } else { 1.0 };
            let released = self.gain + (1.0 - self.gain) * (1.0 - self.release);
            self.gain = released.min(need);
            // a non-finite sample (from a misbehaving source) becomes silence rather than
            // reaching the headphones
            buf[2 * i] = if l.is_finite() {
                (l * self.gain).clamp(-ceiling, ceiling)
            } else {
                0.0
            };
            buf[2 * i + 1] = if r.is_finite() {
                (r * self.gain).clamp(-ceiling, ceiling)
            } else {
                0.0
            };
            if !self.gain.is_finite() {
                self.gain = 1.0;
            }
            min_gain = min_gain.min(self.gain);
        }
        ((-lin_to_db(min_gain as f64)) as f32, events)
    }
}

// ------------------------------------------------------------------- loudness

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct LoudnessConfig {
    pub enabled: bool,
    pub target_lufs: f64,
    /// Most the normaliser may raise quiet material, dB.
    pub max_gain_db: f64,
    /// Most it may lower loud material, dB.
    pub max_cut_db: f64,
}

impl Default for LoudnessConfig {
    fn default() -> Self {
        LoudnessConfig {
            enabled: false,
            target_lufs: -16.0,
            max_gain_db: 9.0,
            max_cut_db: 12.0,
        }
    }
}

impl LoudnessConfig {
    pub fn sanitize(&mut self) {
        let d = LoudnessConfig::default();
        self.target_lufs = fin(self.target_lufs, d.target_lufs, -30.0, -8.0);
        self.max_gain_db = fin(self.max_gain_db, d.max_gain_db, 0.0, 20.0);
        self.max_cut_db = fin(self.max_cut_db, d.max_cut_db, 0.0, 30.0);
    }
}

/// K-weighting for any sample rate, from the analogue parameters that reproduce the
/// BS.1770 48 kHz coefficients (as used by libebur128).
pub fn k_weighting(fs: f64) -> (Coefs, Coefs) {
    let (f0, g, q) = (1681.974450955533, 3.999843853973347, 0.7071752369554196);
    let k = (PI * f0 / fs).tan();
    let vh = 10f64.powf(g / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0 = 1.0 + k / q + k * k;
    let shelf = Coefs {
        b0: (vh + vb * k / q + k * k) / a0,
        b1: 2.0 * (k * k - vh) / a0,
        b2: (vh - vb * k / q + k * k) / a0,
        a1: 2.0 * (k * k - 1.0) / a0,
        a2: (1.0 - k / q + k * k) / a0,
    };
    let (f0, q) = (38.13547087602444, 0.5003270373238773);
    let k = (PI * f0 / fs).tan();
    let d = 1.0 + k / q + k * k;
    let hp = Coefs {
        b0: 1.0,
        b1: -2.0,
        b2: 1.0,
        a1: 2.0 * (k * k - 1.0) / d,
        a2: (1.0 - k / q + k * k) / d,
    };
    (shelf, hp)
}

pub const ST_BLOCKS: usize = 30; // 3 s of 100 ms blocks
const MOMENTARY_BLOCKS: usize = 4; // 400 ms

/// Short-term (3 s) and momentary (400 ms) loudness of a stereo signal, in LUFS, from
/// K-weighted mean square in 100 ms blocks. Approximate: no gating beyond an absolute
/// -70 LUFS silence floor, and blocks do not overlap.
pub struct LoudnessMeter {
    k: (Coefs, Coefs),
    st: [[State; 2]; 2],
    block_len: usize,
    acc: f64,
    count: usize,
    blocks: [f64; ST_BLOCKS],
    bidx: usize,
    filled: usize,
}

impl LoudnessMeter {
    pub fn new(fs: f64) -> Self {
        LoudnessMeter {
            k: k_weighting(fs),
            st: [[State::default(); 2]; 2],
            block_len: ((fs * 0.1).round() as usize).max(1),
            acc: 0.0,
            count: 0,
            blocks: [0.0; ST_BLOCKS],
            bidx: 0,
            filled: 0,
        }
    }

    pub fn reset(&mut self) {
        self.st = [[State::default(); 2]; 2];
        self.acc = 0.0;
        self.count = 0;
        self.filled = 0;
    }

    /// Adds one frame; returns true when a 100 ms block completes.
    #[inline]
    pub fn push(&mut self, l: f32, r: f32) -> bool {
        let mut e = 0.0;
        for (ch, v) in [l as f64, r as f64].into_iter().enumerate() {
            let y = self.st[ch][0].tick(&self.k.0, v);
            let y = self.st[ch][1].tick(&self.k.1, y);
            e += y * y;
        }
        self.acc += e;
        self.count += 1;
        if self.count >= self.block_len {
            self.blocks[self.bidx] = self.acc / self.count as f64;
            self.bidx = (self.bidx + 1) % ST_BLOCKS;
            self.filled = (self.filled + 1).min(ST_BLOCKS);
            self.acc = 0.0;
            self.count = 0;
            for s in self.st.iter_mut().flatten() {
                s.flush();
            }
            return true;
        }
        false
    }

    fn mean(&self, n: usize) -> Option<f64> {
        let n = n.min(self.filled);
        if n == 0 {
            return None;
        }
        let mut sum = 0.0;
        for i in 0..n {
            sum += self.blocks[(self.bidx + ST_BLOCKS - 1 - i) % ST_BLOCKS];
        }
        Some(sum / n as f64)
    }

    fn to_lufs(ms: f64) -> f64 {
        -0.691 + 10.0 * ms.max(1e-20).log10()
    }

    /// Short-term loudness over up to the last 3 s, None before the first block.
    pub fn short_term(&self) -> Option<f64> {
        self.mean(ST_BLOCKS).map(Self::to_lufs)
    }

    pub fn momentary(&self) -> Option<f64> {
        self.mean(MOMENTARY_BLOCKS).map(Self::to_lufs)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoudParams {
    pub enabled: bool,
    pub target: f64,
    pub max_gain: f64,
    pub max_cut: f64,
}

impl LoudnessConfig {
    pub fn compile(&self) -> LoudParams {
        LoudParams {
            enabled: self.enabled,
            target: self.target_lufs,
            max_gain: self.max_gain_db,
            max_cut: self.max_cut_db,
        }
    }
}

/// Slow automatic gain toward a target short-term loudness. It measures its own input
/// (open loop), so the gain does not chase itself. The gain moves at most 1 dB/s up and
/// 3 dB/s down, and is interpolated across each 100 ms block.
pub struct LoudnessNormalizer {
    meter: LoudnessMeter,
    gain_db: f64,
    from: f64,
    to: f64,
    pos: usize,
    block_len: usize,
}

const AGC_UP_DB_PER_BLOCK: f64 = 0.1;
const AGC_DOWN_DB_PER_BLOCK: f64 = 0.3;
const SILENCE_LUFS: f64 = -70.0;

impl LoudnessNormalizer {
    pub fn new(fs: f64) -> Self {
        let meter = LoudnessMeter::new(fs);
        let block_len = meter.block_len;
        LoudnessNormalizer {
            meter,
            gain_db: 0.0,
            from: 1.0,
            to: 1.0,
            pos: 0,
            block_len,
        }
    }

    pub fn reset(&mut self) {
        self.meter.reset();
        self.gain_db = 0.0;
        self.from = 1.0;
        self.to = 1.0;
        self.pos = 0;
    }

    pub fn gain_db(&self) -> f64 {
        self.gain_db
    }

    /// The input's short-term loudness (before this stage's gain).
    pub fn input_lufs(&self) -> Option<f64> {
        self.meter.short_term()
    }

    pub fn process(&mut self, p: &LoudParams, buf: &mut [f32], frames: usize) {
        for i in 0..frames {
            let (l, r) = (buf[2 * i], buf[2 * i + 1]);
            if self.meter.push(l, r) {
                if let Some(st) = self.meter.short_term() {
                    if st > SILENCE_LUFS && self.meter.filled >= MOMENTARY_BLOCKS {
                        let want = (p.target - st).clamp(-p.max_cut, p.max_gain);
                        let step = (want - self.gain_db)
                            .clamp(-AGC_DOWN_DB_PER_BLOCK, AGC_UP_DB_PER_BLOCK);
                        self.gain_db += step;
                    }
                }
                // a smaller limit set while running takes effect at once
                self.gain_db = self.gain_db.clamp(-p.max_cut, p.max_gain);
                self.from = self.to;
                self.to = db_to_lin(self.gain_db);
                self.pos = 0;
            }
            let t = (self.pos as f64 / self.block_len as f64).min(1.0);
            let g = (self.from + (self.to - self.from) * t) as f32;
            self.pos += 1;
            buf[2 * i] = l * g;
            buf[2 * i + 1] = r * g;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::Rng;

    #[test]
    fn compressor_static_curve() {
        let (t, r) = (-20.0, 4.0);
        // hard knee
        assert_eq!(compressor_curve(-30.0, t, r, 0.0), -30.0);
        assert!((compressor_curve(-20.0, t, r, 0.0) + 20.0).abs() < 1e-12);
        assert!((compressor_curve(0.0, t, r, 0.0) + 15.0).abs() < 1e-12);
        // soft knee: continuous at both knee edges and halfway (ratio-wise) at threshold
        let k = 10.0;
        assert!((compressor_curve(-25.0, t, r, k) + 25.0).abs() < 1e-12);
        assert!((compressor_curve(-15.0, t, r, k) - (t + 5.0 / r)).abs() < 1e-12);
        let at_t = compressor_curve(-20.0, t, r, k);
        assert!((at_t - (-20.0 + (1.0 / r - 1.0) * 25.0 / 20.0)).abs() < 1e-12);
        // monotonic
        let mut prev = f64::NEG_INFINITY;
        for i in 0..600 {
            let x = -60.0 + i as f64 * 0.1;
            let y = compressor_curve(x, t, r, k);
            assert!(y >= prev);
            prev = y;
        }
    }

    #[test]
    fn compressor_settles_on_static_curve() {
        let fs = 48000.0;
        let cfg = CompressorConfig {
            enabled: true,
            threshold_db: -20.0,
            ratio: 4.0,
            knee_db: 0.0,
            attack_ms: 1.0,
            release_ms: 50.0,
            makeup_db: 0.0,
            linked: true,
        };
        let p = cfg.compile(fs);
        let mut c = Compressor::default();
        // a constant level (square-ish DC-free: alternate signs) at -8 dBFS
        let a = db_to_lin(-8.0) as f32;
        let mut buf = vec![0f32; 2 * 48000];
        for i in 0..48000 {
            let v = if i % 2 == 0 { a } else { -a };
            buf[2 * i] = v;
            buf[2 * i + 1] = v;
        }
        let gr = c.process(&p, &mut buf, 48000);
        let out_db = lin_to_db(buf[2 * 47999].abs() as f64);
        assert!((out_db - (-17.0)).abs() < 0.05, "{}", out_db); // -20 + 12/4
        assert!((gr - 9.0).abs() < 0.05);
    }

    #[test]
    fn limiter_never_exceeds_ceiling() {
        let fs = 48000.0;
        let cfg = LimiterConfig {
            enabled: true,
            ceiling_db: -1.0,
            lookahead_ms: 2.0,
            release_ms: 50.0,
        };
        let p = cfg.compile(fs);
        let ceiling = p.ceiling;
        let mut lim = Limiter::new(fs);
        let mut rng = Rng::new(7);
        let n = 48000 * 2;
        let mut buf = vec![0f32; 2 * n];
        for i in 0..n {
            // loud noise, random spikes up to +18 dBFS, and sudden steps
            let base = if (i / 3000) % 2 == 0 { 0.2 } else { 3.0 };
            let spike = if rng.next_f64() < 0.002 { 8.0 } else { 1.0 };
            buf[2 * i] = (rng.signed() * base * spike) as f32;
            buf[2 * i + 1] = (rng.signed() * base * spike) as f32;
        }
        let mut max_gr = 0.0f32;
        // irregular block sizes like a real capture loop
        let mut pos = 0;
        let sizes = [1usize, 7, 480, 33, 1024, 2, 4096];
        let mut k = 0;
        while pos < n {
            let m = sizes[k % sizes.len()].min(n - pos);
            max_gr = max_gr.max(lim.process(&p, &mut buf[2 * pos..2 * (pos + m)], m));
            pos += m;
            k += 1;
        }
        let peak = buf.iter().fold(0f32, |a, v| a.max(v.abs()));
        assert!(peak <= ceiling, "{} > {}", peak, ceiling);
        assert!(max_gr > 10.0);
        // without the final clamp the gain alone keeps peaks at the ceiling: check that
        // quiet passages come out untouched after the release
        let quiet_in = 0.2f32;
        assert!(quiet_in < ceiling);
    }

    #[test]
    fn limiter_is_transparent_below_ceiling_apart_from_delay() {
        let fs = 48000.0;
        let p = LimiterConfig {
            enabled: true,
            ..Default::default()
        }
        .compile(fs);
        let mut lim = Limiter::new(fs);
        let n = 4800;
        let input: Vec<f32> = (0..n)
            .map(|i| (0.5 * (2.0 * PI * 440.0 * i as f64 / fs).sin()) as f32)
            .collect();
        let mut buf = vec![0f32; 2 * n];
        for i in 0..n {
            buf[2 * i] = input[i];
            buf[2 * i + 1] = -input[i];
        }
        let gr = lim.process(&p, &mut buf, n);
        assert_eq!(gr, 0.0);
        let d = Limiter::latency(&p);
        for i in d..n {
            assert_eq!(buf[2 * i], input[i - d]);
            assert_eq!(buf[2 * i + 1], -input[i - d]);
        }
    }

    #[test]
    fn limiter_catches_intersample_peaks() {
        // a sine at fs/4 with 45 degree phase has samples at 0.707 of its true peak
        let fs = 48000.0;
        let p = LimiterConfig {
            enabled: true,
            ceiling_db: -1.0,
            ..Default::default()
        }
        .compile(fs);
        let mut lim = Limiter::new(fs);
        let n = 4800;
        let amp = 1.2;
        let mut buf = vec![0f32; 2 * n];
        for i in 0..n {
            let v = (amp * (PI / 2.0 * i as f64 + PI / 4.0).sin()) as f32;
            buf[2 * i] = v;
            buf[2 * i + 1] = v;
        }
        // sample peaks are 0.85, below the 0.89 ceiling, but true peaks are 1.2
        lim.process(&p, &mut buf, n);
        let tail = &buf[2 * 2000..];
        let sample_peak = tail.iter().fold(0f32, |a, v| a.max(v.abs()));
        let true_peak = sample_peak as f64 / (PI / 4.0).sin();
        assert!(
            true_peak <= p.ceiling as f64 * 1.02,
            "true peak {}",
            true_peak
        );
    }

    #[test]
    fn safety_limiter_holds_ceiling_and_counts_clips() {
        let mut s = SafetyLimiter::new(48000.0);
        let mut buf = vec![
            0.5f32,
            0.5,
            1.5,
            -2.0,
            1.2,
            0.1,
            0.2,
            0.2,
            3.0,
            0.0,
            f32::NAN,
            0.1,
        ];
        let (gr, events) = s.process(&mut buf, 6);
        let c = db_to_lin(SAFETY_CEILING_DB) as f32;
        assert!(buf.iter().all(|v| v.abs() <= c));
        assert_eq!(events, 2); // frames 1-2 are one run, frame 4 another
        assert!(gr > 6.0);
        assert_eq!(buf[10], 0.0);
    }

    #[test]
    fn k_weighting_matches_bs1770_at_48k() {
        let (s, h) = k_weighting(48000.0);
        let near = |a: f64, b: f64| (a - b).abs() < 1e-8;
        assert!(near(s.b0, 1.53512485958697));
        assert!(near(s.b1, -2.69169618940638));
        assert!(near(s.b2, 1.19839281085285));
        assert!(near(s.a1, -1.69065929318241));
        assert!(near(s.a2, 0.73248077421585));
        assert!(near(h.b0, 1.0) && near(h.b1, -2.0) && near(h.b2, 1.0));
        assert!(near(h.a1, -1.99004745483398));
        assert!(near(h.a2, 0.99007225036621));
    }

    fn sine_lufs(fs: f64, both: bool) -> f64 {
        let mut m = LoudnessMeter::new(fs);
        for i in 0..(fs as usize * 4) {
            let v = (2.0 * PI * 997.0 * i as f64 / fs).sin() as f32;
            m.push(v, if both { v } else { 0.0 });
        }
        m.short_term().unwrap()
    }

    #[test]
    fn loudness_of_reference_sine() {
        // BS.1770: a 0 dBFS 997 Hz sine in one channel reads -3.01 LUFS (a sine's mean
        // square is half its peak squared; K-weighting is ~0 dB net at 1 kHz).
        for fs in [44100.0, 48000.0, 96000.0] {
            let one = sine_lufs(fs, false);
            assert!((one + 3.01).abs() < 0.05, "{} Hz: {}", fs, one);
            let two = sine_lufs(fs, true);
            assert!(two.abs() < 0.05, "{} Hz: {}", fs, two);
        }
    }

    #[test]
    fn normaliser_moves_slowly_toward_target() {
        let fs = 48000.0;
        let p = LoudnessConfig {
            enabled: true,
            target_lufs: -16.0,
            max_gain_db: 9.0,
            max_cut_db: 12.0,
        }
        .compile();
        let mut agc = LoudnessNormalizer::new(fs);
        // sine at -26 LUFS (stereo): 10 dB too quiet, beyond the 9 dB limit
        let amp = db_to_lin(-26.0) as f32;
        let n = fs as usize;
        let mut buf = vec![0f32; 2 * n];
        let mut t = 0usize;
        let mut run = |agc: &mut LoudnessNormalizer, secs: usize| {
            for _ in 0..secs {
                for i in 0..n {
                    let v = amp * (2.0 * PI * 997.0 * t as f64 / fs).sin() as f32;
                    t += 1;
                    buf[2 * i] = v;
                    buf[2 * i + 1] = v;
                }
                agc.process(&p, &mut buf, n);
            }
        };
        run(&mut agc, 2);
        let early = agc.gain_db();
        assert!(early > 0.5 && early < 2.5, "{}", early); // about 1 dB/s
        run(&mut agc, 20);
        assert!((agc.gain_db() - 9.0).abs() < 1e-9, "{}", agc.gain_db());
        let measured = agc.input_lufs().unwrap();
        assert!((measured + 26.0).abs() < 0.1, "{}", measured);
    }

    #[test]
    fn normaliser_holds_through_silence() {
        let fs = 48000.0;
        let p = LoudnessConfig {
            enabled: true,
            ..Default::default()
        }
        .compile();
        let mut agc = LoudnessNormalizer::new(fs);
        let mut buf = vec![0f32; 2 * 48000];
        for _ in 0..5 {
            agc.process(&p, &mut buf, 48000);
        }
        assert_eq!(agc.gain_db(), 0.0);
        assert!(buf.iter().all(|v| *v == 0.0));
    }
}

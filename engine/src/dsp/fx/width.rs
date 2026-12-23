//! Stereo tools: bass management (mono bass below a crossover), stereo width (mid/side),
//! channel balance and mono fold-down.

use super::biquad::{Coefs, FilterKind, State};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct BassConfig {
    /// Sum both channels' bass below the crossover to the centre (mono bass).
    pub enabled: bool,
    pub crossover_hz: f64,
}

impl Default for BassConfig {
    fn default() -> Self {
        BassConfig {
            enabled: false,
            crossover_hz: 80.0,
        }
    }
}

impl BassConfig {
    pub fn sanitize(&mut self) {
        self.crossover_hz = if self.crossover_hz.is_finite() {
            self.crossover_hz.clamp(40.0, 250.0)
        } else {
            80.0
        };
    }

    /// Linkwitz-Riley 4th order: two Butterworth sections each side. Low plus high sums to
    /// an all-pass, so a centred signal keeps a flat magnitude.
    pub fn compile(&self, fs: f64) -> BassParams {
        let q = std::f64::consts::FRAC_1_SQRT_2;
        BassParams {
            enabled: self.enabled,
            lp: Coefs::design(FilterKind::LowPass, fs, self.crossover_hz, q, 0.0),
            hp: Coefs::design(FilterKind::HighPass, fs, self.crossover_hz, q, 0.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BassParams {
    pub enabled: bool,
    pub lp: Coefs,
    pub hp: Coefs,
}

#[derive(Default)]
pub struct BassManager {
    st: [[State; 4]; 2], // per channel: lp, lp, hp, hp
}

impl BassManager {
    pub fn reset(&mut self) {
        *self = BassManager::default();
    }

    pub fn process(&mut self, p: &BassParams, buf: &mut [f32], frames: usize) {
        for i in 0..frames {
            let mut low = 0.0;
            let mut high = [0.0; 2];
            for ch in 0..2 {
                let x = buf[2 * i + ch] as f64;
                let s = &mut self.st[ch];
                let a = s[0].tick(&p.lp, x);
                let lo = s[1].tick(&p.lp, a);
                let b = s[2].tick(&p.hp, x);
                high[ch] = s[3].tick(&p.hp, b);
                low += lo;
            }
            let mono = 0.5 * low;
            buf[2 * i] = (high[0] + mono) as f32;
            buf[2 * i + 1] = (high[1] + mono) as f32;
        }
        for s in self.st.iter_mut().flatten() {
            s.flush();
        }
    }
}

/// Width, balance and mono, compiled to gains.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StereoParams {
    /// Side gain: 0 mono, 1 unchanged, 2 twice as wide.
    pub width: f32,
    pub gain_l: f32,
    pub gain_r: f32,
    pub mono: bool,
}

impl StereoParams {
    pub const NEUTRAL: StereoParams = StereoParams {
        width: 1.0,
        gain_l: 1.0,
        gain_r: 1.0,
        mono: false,
    };

    /// `width_percent` 0 to 200, `balance` -100 (left) to 100 (right). Balance only turns
    /// the far side down, so the centre stays at 0 dB.
    pub fn new(width_percent: f64, balance: f64, mono: bool) -> Self {
        let b = (balance / 100.0).clamp(-1.0, 1.0) as f32;
        StereoParams {
            width: (width_percent / 100.0).clamp(0.0, 2.0) as f32,
            gain_l: (1.0 - b).min(1.0),
            gain_r: (1.0 + b).min(1.0),
            mono,
        }
    }

    pub fn is_neutral(&self) -> bool {
        *self == StereoParams::NEUTRAL
    }
}

/// Applies width, balance and mono with 10 ms smoothing on the gains so moving a control
/// does not click.
pub struct StereoStage {
    // f64 so the smoothing reaches its target instead of stalling a few ULPs short
    width: f64,
    gl: f64,
    gr: f64,
    mono: f64,
    k: f64,
}

impl StereoStage {
    pub fn new(fs: f64) -> Self {
        StereoStage {
            width: 1.0,
            gl: 1.0,
            gr: 1.0,
            mono: 0.0,
            k: 1.0 - (-1.0 / (0.01 * fs)).exp(),
        }
    }

    /// True when the gains have reached neutral, so the stage can be skipped.
    pub fn settled_neutral(&self, p: &StereoParams) -> bool {
        p.is_neutral() && self.width == 1.0 && self.gl == 1.0 && self.gr == 1.0 && self.mono == 0.0
    }

    pub fn process(&mut self, p: &StereoParams, buf: &mut [f32], frames: usize) {
        let mono_t = if p.mono { 1.0 } else { 0.0 };
        let (tw, tl, tr) = (p.width as f64, p.gain_l as f64, p.gain_r as f64);
        let k = self.k;
        for i in 0..frames {
            self.width += (tw - self.width) * k;
            self.gl += (tl - self.gl) * k;
            self.gr += (tr - self.gr) * k;
            self.mono += (mono_t - self.mono) * k;
            let (l, r) = (buf[2 * i] as f64, buf[2 * i + 1] as f64);
            let m = 0.5 * (l + r);
            let s = 0.5 * (l - r) * self.width * (1.0 - self.mono);
            buf[2 * i] = ((m + s) * self.gl) as f32;
            buf[2 * i + 1] = ((m - s) * self.gr) as f32;
        }
        // snap when close, so the stage can switch itself off exactly
        let snap = |v: &mut f64, t: f64| {
            if (*v - t).abs() < 1e-9 {
                *v = t;
            }
        };
        snap(&mut self.width, tw);
        snap(&mut self.gl, tl);
        snap(&mut self.gr, tr);
        snap(&mut self.mono, mono_t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn tone(f: f64, l: f64, r: f64, n: usize) -> Vec<f32> {
        let mut v = vec![0f32; 2 * n];
        for i in 0..n {
            let s = (2.0 * PI * f * i as f64 / 48000.0).sin();
            v[2 * i] = (s * l) as f32;
            v[2 * i + 1] = (s * r) as f32;
        }
        v
    }

    fn rms(buf: &[f32], ch: usize, from: usize) -> f64 {
        let n = buf.len() / 2;
        let e: f64 = (from..n).map(|i| (buf[2 * i + ch] as f64).powi(2)).sum();
        (e / (n - from) as f64).sqrt()
    }

    #[test]
    fn bass_management_is_flat_for_centred_sound() {
        let p = BassConfig {
            enabled: true,
            crossover_hz: 80.0,
        }
        .compile(48000.0);
        for f in [30.0, 80.0, 200.0, 2000.0] {
            let mut bm = BassManager::default();
            let mut b = tone(f, 1.0, 1.0, 48000);
            bm.process(&p, &mut b, 48000);
            let g = rms(&b, 0, 24000) / std::f64::consts::FRAC_1_SQRT_2;
            assert!((20.0 * g.log10()).abs() < 0.05, "{} Hz: {}", f, g);
        }
    }

    #[test]
    fn bass_management_monos_low_end_only() {
        let p = BassConfig {
            enabled: true,
            crossover_hz: 100.0,
        }
        .compile(48000.0);
        let mut bm = BassManager::default();
        let mut b = tone(30.0, 1.0, 0.0, 48000);
        bm.process(&p, &mut b, 48000);
        let (l, r) = (rms(&b, 0, 24000), rms(&b, 1, 24000));
        assert!((l / r - 1.0).abs() < 0.1, "{} {}", l, r); // centred
        let mut bm = BassManager::default();
        let mut b = tone(3000.0, 1.0, 0.0, 48000);
        bm.process(&p, &mut b, 48000);
        assert!(rms(&b, 1, 24000) < 0.001); // highs stay put
    }

    #[test]
    fn width_scales_side_energy_and_keeps_mid() {
        let n = 48000;
        let mut st = StereoStage::new(48000.0);
        let mut b = tone(500.0, 1.0, 0.0, n);
        st.process(&StereoParams::new(200.0, 0.0, false), &mut b, n);
        // L only: mid = side = 0.5; width 2 -> L = 1.5, R = -0.5
        let (l, r) = (rms(&b, 0, n / 2), rms(&b, 1, n / 2));
        assert!((l / std::f64::consts::FRAC_1_SQRT_2 - 1.5).abs() < 0.01);
        assert!((r / std::f64::consts::FRAC_1_SQRT_2 - 0.5).abs() < 0.01);
        // centred sound is unchanged by any width
        let mut st = StereoStage::new(48000.0);
        let mut b = tone(500.0, 1.0, 1.0, n);
        let orig = b.clone();
        st.process(&StereoParams::new(0.0, 0.0, false), &mut b, n);
        for (a, o) in b.iter().zip(orig.iter()) {
            assert!((a - o).abs() < 1e-6);
        }
    }

    #[test]
    fn balance_and_mono() {
        let n = 48000;
        let mut st = StereoStage::new(48000.0);
        let mut b = tone(500.0, 1.0, 1.0, n);
        st.process(&StereoParams::new(100.0, 50.0, false), &mut b, n);
        assert!((rms(&b, 0, n / 2) / rms(&b, 1, n / 2) - 0.5).abs() < 0.001);
        let mut st = StereoStage::new(48000.0);
        let mut b = tone(500.0, 1.0, -1.0, n);
        st.process(&StereoParams::new(100.0, 0.0, true), &mut b, n);
        assert!(rms(&b, 0, n / 2) < 1e-4 && rms(&b, 1, n / 2) < 1e-4); // out of phase folds to silence
        assert!(st.settled_neutral(&StereoParams::NEUTRAL) == false);
    }
}

//! Headphone crossfeed in the Bauer stereophonic-to-binaural style (the approach of
//! Boris Mikhaylov's bs2b): each ear also hears the other channel through a first-order
//! low-pass at a reduced level, and the direct path gets a gentle complementary high
//! shelf, so low frequencies blend like speakers in a room while the overall tonal
//! balance stays level. Written from the published design formulas.
//!
//! Note: the spatial renderer's output is already binaural, so crossfeed is mainly useful
//! with spatial processing bypassed or for listeners who like extra blend. Off by default.

use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CrossfeedConfig {
    pub enabled: bool,
    /// Corner of the low-passed cross path, Hz (300 to 2000; bs2b's default is 700).
    pub cutoff_hz: f64,
    /// Strength in dB (1 to 15): how much quieter the far channel's low end is, roughly.
    pub feed_db: f64,
}

impl Default for CrossfeedConfig {
    fn default() -> Self {
        CrossfeedConfig {
            enabled: false,
            cutoff_hz: 700.0,
            feed_db: 4.5,
        }
    }
}

impl CrossfeedConfig {
    pub fn sanitize(&mut self) {
        let d = CrossfeedConfig::default();
        self.cutoff_hz = if self.cutoff_hz.is_finite() {
            self.cutoff_hz.clamp(300.0, 2000.0)
        } else {
            d.cutoff_hz
        };
        self.feed_db = if self.feed_db.is_finite() {
            self.feed_db.clamp(1.0, 15.0)
        } else {
            d.feed_db
        };
    }

    pub fn compile(&self, fs: f64) -> CrossfeedParams {
        let level = self.feed_db;
        let gb_lo = level * -5.0 / 6.0 - 3.0;
        let gb_hi = level / 6.0 - 3.0;
        let g_lo = 10f64.powf(gb_lo / 20.0);
        let g_hi = 1.0 - 10f64.powf(gb_hi / 20.0);
        let fc_hi = self.cutoff_hz * 2f64.powf((gb_lo - 20.0 * g_hi.log10()) / 12.0);
        let x = (-2.0 * PI * self.cutoff_hz / fs).exp();
        let (b1_lo, a0_lo) = (x, g_lo * (1.0 - x));
        let x = (-2.0 * PI * fc_hi.min(fs * 0.45) / fs).exp();
        let (b1_hi, a0_hi, a1_hi) = (x, 1.0 - g_hi * (1.0 - x), -x);
        CrossfeedParams {
            enabled: self.enabled,
            a0_lo,
            b1_lo,
            a0_hi,
            a1_hi,
            b1_hi,
            gain: 1.0 / (1.0 - g_hi + g_lo),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CrossfeedParams {
    pub enabled: bool,
    a0_lo: f64,
    b1_lo: f64,
    a0_hi: f64,
    a1_hi: f64,
    b1_hi: f64,
    gain: f64,
}

#[derive(Default)]
pub struct Crossfeed {
    lo: [f64; 2],
    hi_in: [f64; 2],
    hi: [f64; 2],
}

impl Crossfeed {
    pub fn reset(&mut self) {
        *self = Crossfeed::default();
    }

    pub fn process(&mut self, p: &CrossfeedParams, buf: &mut [f32], frames: usize) {
        for i in 0..frames {
            let x = [buf[2 * i] as f64, buf[2 * i + 1] as f64];
            for (ch, &xc) in x.iter().enumerate() {
                self.lo[ch] = p.a0_lo * xc + p.b1_lo * self.lo[ch];
                self.hi[ch] = p.a0_hi * xc + p.a1_hi * self.hi_in[ch] + p.b1_hi * self.hi[ch];
                self.hi_in[ch] = xc;
            }
            buf[2 * i] = ((self.hi[0] + self.lo[1]) * p.gain) as f32;
            buf[2 * i + 1] = ((self.hi[1] + self.lo[0]) * p.gain) as f32;
        }
        for v in self.lo.iter_mut().chain(self.hi.iter_mut()) {
            if v.abs() < 1e-25 {
                *v = 0.0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(cfg: &CrossfeedConfig, f: f64, left: f64, right: f64) -> (f64, f64) {
        let fs = 48000.0;
        let p = cfg.compile(fs);
        let mut c = Crossfeed::default();
        let n = 24000;
        let mut buf = vec![0f32; 2 * n];
        for i in 0..n {
            let s = (2.0 * PI * f * i as f64 / fs).sin();
            buf[2 * i] = (s * left) as f32;
            buf[2 * i + 1] = (s * right) as f32;
        }
        c.process(&p, &mut buf, n);
        let (mut el, mut er) = (0.0, 0.0);
        for i in n / 2..n {
            el += (buf[2 * i] as f64).powi(2);
            er += (buf[2 * i + 1] as f64).powi(2);
        }
        let norm = 0.5 * (n / 2) as f64;
        ((el / norm).sqrt(), (er / norm).sqrt())
    }

    #[test]
    fn mono_bass_passes_at_unity() {
        let cfg = CrossfeedConfig {
            enabled: true,
            ..Default::default()
        };
        let (l, r) = run(&cfg, 40.0, 1.0, 1.0);
        assert!(
            (l - 1.0).abs() < 0.02 && (r - 1.0).abs() < 0.02,
            "{} {}",
            l,
            r
        );
    }

    #[test]
    fn hard_panned_bass_reaches_the_other_ear() {
        let cfg = CrossfeedConfig {
            enabled: true,
            cutoff_hz: 700.0,
            feed_db: 4.5,
        };
        let (l, r) = run(&cfg, 60.0, 1.0, 0.0);
        let ratio_db = 20.0 * (r / l).log10();
        // the far ear hears the near ear's bass a few dB down (bs2b "4.5 dB" setting)
        assert!(ratio_db < -3.0 && ratio_db > -8.0, "{}", ratio_db);
        // the two ears' bass adds back to the input amplitude (so mono stays at unity)
        assert!((l + r - 1.0).abs() < 0.03, "{}", l + r);
        // high frequencies stay mostly in their own ear
        let (l, r) = run(&cfg, 8000.0, 1.0, 0.0);
        assert!(20.0 * (r / l).log10() < -20.0);
        // more feed means more blend
        let strong = CrossfeedConfig {
            feed_db: 12.0,
            ..cfg.clone()
        };
        let weak = CrossfeedConfig {
            feed_db: 2.0,
            ..cfg
        };
        let (sl, sr) = run(&strong, 60.0, 1.0, 0.0);
        let (wl, wr) = run(&weak, 60.0, 1.0, 0.0);
        assert!(sr / sl < wr / wl);
    }
}

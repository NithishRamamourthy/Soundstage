//! The calibration test signal: short band-limited pink-noise bursts.
//!
//! Pink noise (equal energy per octave) covers the whole range where the ear's direction
//! cues live: interaural time differences below about 1.5 kHz, level differences above it,
//! and the pinna's spectral notches between roughly 4 and 12 kHz, which carry elevation
//! and front/back. The band is limited to 200 Hz .. 14 kHz so headphone bass and the
//! measured responses' least reliable top octave do not dominate. Bursts with smooth
//! ramps give the onsets that localisation relies on, without clicks.
//!
//! The generator allocates nothing after `new` and runs on the engine's test-sound thread.
//! Distance is cued by level (1/r against the 2 m reference) and a small air-absorption
//! treble loss, the same models the speaker layout uses (dsp/layouts.rs). These are the
//! only distance cues in a dry headphone signal; they do not depend on the ear profile,
//! which is why distance carries little weight in the score (see scoring.rs).

use crate::dsp::layouts::{air_coefficient, distance_gain};
use crate::dsp::Rng;

/// One burst's length, its fade in and out, the gap between bursts, bursts per group and
/// the pause after a group (milliseconds).
pub const BURST_MS: u32 = 250;
pub const RAMP_MS: u32 = 15;
pub const GAP_MS: u32 = 150;
pub const BURSTS: u32 = 3;
pub const PAUSE_MS: u32 = 900;
/// Level of the noise before distance gain, as a linear peak-ish scale. Pink noise at this
/// scale sits around -24 dBFS RMS, leaving room for the near-distance boost (+6 dB) and
/// the renderer's own gains.
pub const BASE_SCALE: f64 = 0.12;
/// Random level change per burst group, +-dB, so loudness alone is a weaker cue.
pub const ROVE_DB: f64 = 2.0;

pub const PASS_LOW_HZ: f64 = 200.0;
pub const PASS_HIGH_HZ: f64 = 14000.0;

/// What one calibration trial plays. Plain data, copied into the engine options.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalibSignal {
    /// Metres from the listener; 2 m is the reference level.
    pub distance_m: f64,
    /// Overall trim in dB.
    pub gain_db: f64,
    /// Seed for the noise and the level rove, so a trial can be reproduced.
    pub seed: u64,
}

impl Default for CalibSignal {
    fn default() -> Self {
        CalibSignal {
            distance_m: crate::dsp::layouts::REFERENCE_DISTANCE,
            gain_db: 0.0,
            seed: 1,
        }
    }
}

/// A second-order section (RBJ cookbook), direct form I.
#[derive(Clone, Copy, Debug)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl Biquad {
    fn new(b: [f64; 3], a: [f64; 3]) -> Biquad {
        Biquad {
            b0: b[0] / a[0],
            b1: b[1] / a[0],
            b2: b[2] / a[0],
            a1: a[1] / a[0],
            a2: a[2] / a[0],
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    /// Butterworth (Q = 1/sqrt 2) high- or low-pass.
    fn butterworth(sample_rate: f64, freq: f64, high: bool) -> Biquad {
        let w0 = 2.0 * std::f64::consts::PI * freq.min(0.45 * sample_rate) / sample_rate;
        let (cw, sw) = (w0.cos(), w0.sin());
        let alpha = sw / std::f64::consts::SQRT_2;
        let a = [1.0 + alpha, -2.0 * cw, 1.0 - alpha];
        if high {
            Biquad::new([(1.0 + cw) / 2.0, -(1.0 + cw), (1.0 + cw) / 2.0], a)
        } else {
            Biquad::new([(1.0 - cw) / 2.0, 1.0 - cw, (1.0 - cw) / 2.0], a)
        }
    }

    #[inline]
    fn run(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

/// Produces the burst pattern sample by sample.
pub struct BurstGenerator {
    rng: Rng,
    pink: [f64; 7],
    hp: Biquad,
    lp: Biquad,
    air: f64,
    air_state: f64,
    pos: u64,
    burst: u64,
    ramp: u64,
    gap: u64,
    period: u64,
    scale: f64,
    rove: f64,
}

impl BurstGenerator {
    pub fn new(signal: CalibSignal, sample_rate: u32) -> BurstGenerator {
        let sr = sample_rate.max(8000) as f64;
        let ms = |v: u32| (sr * v as f64 / 1000.0).round() as u64;
        let (burst, gap) = (ms(BURST_MS), ms(GAP_MS));
        let distance = signal.distance_m.clamp(
            crate::dsp::layouts::MIN_DISTANCE,
            crate::dsp::layouts::MAX_DISTANCE,
        );
        let scale = BASE_SCALE
            * distance_gain(distance)
            * 10f64.powf(signal.gain_db.clamp(-40.0, 12.0) / 20.0);
        let mut g = BurstGenerator {
            rng: Rng::new(signal.seed),
            pink: [0.0; 7],
            hp: Biquad::butterworth(sr, PASS_LOW_HZ, true),
            lp: Biquad::butterworth(sr, PASS_HIGH_HZ, false),
            air: air_coefficient(distance, sr) as f64,
            air_state: 0.0,
            pos: 0,
            burst,
            ramp: ms(RAMP_MS).max(1),
            gap,
            period: BURSTS as u64 * burst + (BURSTS as u64 - 1) * gap + ms(PAUSE_MS),
            scale,
            rove: 1.0,
        };
        g.next_rove();
        g
    }

    fn next_rove(&mut self) {
        self.rove = 10f64.powf(ROVE_DB * self.rng.signed() / 20.0);
    }

    /// The envelope (0..1) at a position within the pattern.
    fn envelope(&self, p: u64) -> f64 {
        let slot = self.burst + self.gap;
        let k = p / slot;
        if k >= BURSTS as u64 {
            return 0.0;
        }
        let t = p % slot;
        if t >= self.burst {
            return 0.0;
        }
        let edge = t.min(self.burst - 1 - t);
        if edge >= self.ramp {
            1.0
        } else {
            // Raised cosine.
            0.5 - 0.5 * (std::f64::consts::PI * edge as f64 / self.ramp as f64).cos()
        }
    }

    /// The next sample.
    #[inline]
    pub fn next(&mut self) -> f32 {
        let p = self.pos % self.period;
        if p == 0 && self.pos > 0 {
            self.next_rove();
        }
        self.pos += 1;
        // Paul Kellet's refined pink noise filter (accurate to about +-0.05 dB above
        // 9 Hz at 44.1 kHz).
        let white = self.rng.signed();
        let b = &mut self.pink;
        b[0] = 0.99886 * b[0] + white * 0.0555179;
        b[1] = 0.99332 * b[1] + white * 0.0750759;
        b[2] = 0.96900 * b[2] + white * 0.1538520;
        b[3] = 0.86650 * b[3] + white * 0.3104856;
        b[4] = 0.55000 * b[4] + white * 0.5329522;
        b[5] = -0.7616 * b[5] - white * 0.0168980;
        let pink = (b[0] + b[1] + b[2] + b[3] + b[4] + b[5] + b[6] + white * 0.5362) * 0.11;
        b[6] = white * 0.115926;
        let band = self.lp.run(self.hp.run(pink));
        self.air_state += self.air * (band - self.air_state);
        let env = self.envelope(p);
        (self.air_state * env * self.scale * self.rove) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::fft::{fft, Complex};

    fn render(signal: CalibSignal, n: usize) -> Vec<f32> {
        let mut g = BurstGenerator::new(signal, 48000);
        (0..n).map(|_| g.next()).collect()
    }

    #[test]
    fn bursts_follow_the_pattern() {
        let sr = 48000.0;
        let ms = |v: u32| (sr * v as f64 / 1000.0) as usize;
        let x = render(CalibSignal::default(), ms(4000));
        let rms = |a: usize, b: usize| {
            (x[a..b].iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / (b - a) as f64).sqrt()
        };
        // Inside the first burst there is sound; in the gap and the pause there is none.
        assert!(rms(ms(50), ms(200)) > 0.005);
        assert_eq!(rms(ms(BURST_MS) + 10, ms(BURST_MS + GAP_MS) - 10), 0.0);
        let group = BURSTS * BURST_MS + (BURSTS - 1) * GAP_MS;
        assert_eq!(rms(ms(group) + 10, ms(group + PAUSE_MS) - 10), 0.0);
        // The pattern repeats.
        let period = ms(group + PAUSE_MS);
        assert!(rms(period + ms(50), period + ms(200)) > 0.005);
        // Smooth onset: the very first samples are tiny.
        assert!(x[0].abs() < 1e-4 && x[1].abs() < 1e-3);
        assert!(x.iter().all(|v| v.abs() < 1.0 && v.is_finite()));
    }

    fn band_energy(x: &[f32], sr: f64, lo: f64, hi: f64) -> f64 {
        let n = 1 << 15;
        let mut a: Vec<Complex> = x[..n]
            .iter()
            .map(|&v| Complex::new(v as f64, 0.0))
            .collect();
        fft(&mut a, false);
        let bin = sr / n as f64;
        (1..n / 2)
            .filter(|&k| (k as f64 * bin) >= lo && (k as f64 * bin) < hi)
            .map(|k| a[k].norm_sqr())
            .sum()
    }

    #[test]
    fn spectrum_is_pink_and_band_limited() {
        // A long stretch of bursts (the gaps only scale every band alike).
        let x = render(
            CalibSignal {
                seed: 7,
                ..Default::default()
            },
            48000 * 2,
        );
        let e = |lo, hi| band_energy(&x, 48000.0, lo, hi);
        let mid1 = e(500.0, 1000.0);
        let mid2 = e(2000.0, 4000.0);
        let low = e(20.0, 60.0);
        let top = e(20000.0, 24000.0);
        // Pink: octaves carry similar energy (within 3 dB here).
        let ratio_db = 10.0 * (mid1 / mid2).log10();
        assert!(ratio_db.abs() < 3.0, "500-1k vs 2k-4k: {:.1} dB", ratio_db);
        // Band limits: far below the passband the octave is at least 15 dB down.
        assert!(10.0 * (mid1 / low).log10() > 15.0);
        assert!(10.0 * (mid2 / top).log10() > 15.0);
    }

    #[test]
    fn distance_changes_level_by_the_layout_law() {
        let rms = |d: f64| {
            let x = render(
                CalibSignal {
                    distance_m: d,
                    seed: 3,
                    ..Default::default()
                },
                48000,
            );
            (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
        };
        let near_db = 20.0 * (rms(1.0) / rms(4.0)).log10();
        // 1/r: 1 m vs 4 m is 12 dB (air absorption at 4 m takes a little treble).
        assert!((near_db - 12.0).abs() < 0.6, "{:.2} dB", near_db);
    }

    #[test]
    fn the_same_seed_gives_the_same_signal() {
        assert_eq!(
            render(
                CalibSignal {
                    seed: 9,
                    ..Default::default()
                },
                2000
            ),
            render(
                CalibSignal {
                    seed: 9,
                    ..Default::default()
                },
                2000
            )
        );
        assert_ne!(
            render(
                CalibSignal {
                    seed: 9,
                    ..Default::default()
                },
                2000
            ),
            render(
                CalibSignal {
                    seed: 10,
                    ..Default::default()
                },
                2000
            )
        );
    }
}

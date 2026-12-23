//! The interpolation kernel the output queue resamples with: a Hann-windowed sinc,
//! precomputed as a polyphase table so the audio thread never calls sin or cos.
//!
//! The kernel is evaluated at `PHASES + 1` evenly spaced fractional positions; a position
//! in between is found by linear interpolation of the two neighbouring phases. Each phase
//! is normalised to a gain of exactly one, so steady (DC) signals pass unchanged whatever
//! the fractional position.
//!
//! When the source runs faster than the output (96 kHz into 48 kHz, say) the cutoff drops
//! below the source's Nyquist frequency so content the output cannot carry is filtered
//! instead of folding back as aliasing, and the kernel is made twice as long to keep the
//! filter's slope steep at the lower cutoff.

use std::f64::consts::PI;

/// Number of fractional positions the table holds (plus one for the end point).
pub const PHASES: usize = 256;
/// The longest kernel half-width in input frames (taps on each side of the position).
pub const MAX_HALF: usize = 16;

pub struct SincTable {
    /// Taps either side of the interpolation point: `2 * half` taps in all, at offsets
    /// `-(half - 1) ..= half` from the frame at or before the point.
    half: usize,
    cutoff: f64,
    /// `(PHASES + 1) * 2 * half` coefficients, phase-major.
    coef: Box<[f32]>,
}

impl SincTable {
    /// A kernel with `half` taps per side and a cutoff relative to the input's Nyquist
    /// frequency (1.0 = no extra filtering).
    pub fn new(half: usize, cutoff: f64) -> Self {
        let half = half.clamp(2, MAX_HALF);
        let cutoff = if cutoff.is_finite() {
            cutoff.clamp(0.05, 1.0)
        } else {
            1.0
        };
        let taps = 2 * half;
        let mut coef = vec![0f32; (PHASES + 1) * taps].into_boxed_slice();
        for p in 0..=PHASES {
            let t = p as f64 / PHASES as f64;
            let row = &mut coef[p * taps..(p + 1) * taps];
            let mut sum = 0f64;
            let mut vals = [0f64; 2 * MAX_HALF];
            for (j, v) in vals.iter_mut().enumerate().take(taps) {
                let k = j as i64 - (half as i64 - 1);
                let d = t - k as f64;
                let x = cutoff * d;
                let sinc = if x.abs() < 1e-12 {
                    1.0
                } else {
                    (PI * x).sin() / (PI * x)
                };
                let w = if d.abs() >= half as f64 {
                    0.0
                } else {
                    0.5 + 0.5 * (PI * d / half as f64).cos()
                };
                *v = sinc * w;
                sum += *v;
            }
            for j in 0..taps {
                row[j] = (vals[j] / sum) as f32;
            }
        }
        SincTable { half, cutoff, coef }
    }

    /// The kernel for a resampling ratio (input rate / output rate). Equal or slower
    /// sources keep the short kernel and full bandwidth; faster sources get a longer
    /// kernel with the cutoff just below the output's Nyquist frequency.
    pub fn for_ratio(base_ratio: f64) -> Self {
        // A NaN ratio takes the short kernel, as an equal or slower source does.
        if base_ratio > 1.02 {
            SincTable::new(16, 0.9 / base_ratio)
        } else {
            SincTable::new(8, 1.0)
        }
    }

    pub fn half(&self) -> usize {
        self.half
    }

    #[allow(dead_code)]
    pub fn cutoff(&self) -> f64 {
        self.cutoff
    }

    /// Interpolates one stereo frame at fractional position `t` (0 <= t < 1) after the
    /// frame `get(0)`. `get(k)` returns the frame at offset `k` for `k` in
    /// `-(half - 1) ..= half`.
    #[inline]
    pub fn interpolate(&self, t: f64, mut get: impl FnMut(i64) -> (f32, f32)) -> (f32, f32) {
        let taps = 2 * self.half;
        let pos = (t.clamp(0.0, 1.0) * PHASES as f64).min(PHASES as f64);
        let p = (pos as usize).min(PHASES - 1);
        let frac = (pos - p as f64) as f32;
        let a = &self.coef[p * taps..(p + 1) * taps];
        let b = &self.coef[(p + 1) * taps..(p + 2) * taps];
        let first = -(self.half as i64 - 1);
        let (mut l, mut r) = (0f32, 0f32);
        for j in 0..taps {
            let c = a[j] + (b[j] - a[j]) * frac;
            let (x, y) = get(first + j as i64);
            l += x * c;
            r += y * c;
        }
        (l, r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_phase_has_unity_gain() {
        for table in [
            SincTable::new(8, 1.0),
            SincTable::for_ratio(2.0),
            SincTable::for_ratio(4.0),
        ] {
            let taps = 2 * table.half;
            for p in 0..=PHASES {
                let s: f32 = table.coef[p * taps..(p + 1) * taps].iter().sum();
                assert!((s - 1.0).abs() < 1e-5, "phase {} sums to {}", p, s);
            }
        }
    }

    #[test]
    fn zero_offset_returns_the_sample_itself() {
        let table = SincTable::new(8, 1.0);
        let signal = |k: i64| -> (f32, f32) { ((k as f32 * 0.37).sin(), (k as f32 * 0.11).cos()) };
        let (l, r) = table.interpolate(0.0, signal);
        let (l0, r0) = signal(0);
        assert!((l - l0).abs() < 1e-5 && (r - r0).abs() < 1e-5);
    }

    #[test]
    fn halfway_on_a_slow_sine_matches_the_true_value() {
        let table = SincTable::new(8, 1.0);
        let w = 2.0 * PI * 1000.0 / 48000.0;
        let signal = |k: i64| -> (f32, f32) {
            let v = (w * k as f64).sin() as f32;
            (v, -v)
        };
        for &t in &[0.25, 0.5, 0.75, 0.123] {
            let (l, r) = table.interpolate(t, signal);
            let truth = (w * t).sin() as f32;
            assert!((l - truth).abs() < 1e-3, "t {}: {} vs {}", t, l, truth);
            assert!((r + truth).abs() < 1e-3);
        }
    }

    #[test]
    fn ratio_picks_kernel() {
        assert_eq!(SincTable::for_ratio(1.0).half(), 8);
        assert_eq!(SincTable::for_ratio(44100.0 / 48000.0).half(), 8);
        let down = SincTable::for_ratio(2.0);
        assert_eq!(down.half(), 16);
        assert!((down.cutoff() - 0.45).abs() < 1e-9);
    }
}

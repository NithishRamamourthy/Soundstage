//! Second-order filters from Robert Bristow-Johnson's "Audio EQ Cookbook": coefficient
//! design (in f64), the response of a designed filter, and a transposed direct form II
//! state kept in f64 so low, narrow bands stay quiet and accurate.

use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

/// The cookbook's filter shapes. `BandPass` is the constant 0 dB peak form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FilterKind {
    Peaking,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
    Notch,
    BandPass,
}

/// Normalised coefficients (a0 = 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coefs {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Default for Coefs {
    fn default() -> Self {
        Coefs::IDENTITY
    }
}

impl Coefs {
    pub const IDENTITY: Coefs = Coefs {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
    };

    /// Designs one filter. `f0` is clamped below Nyquist and `q` to a sane minimum, so any
    /// input gives a stable filter.
    pub fn design(kind: FilterKind, fs: f64, f0: f64, q: f64, gain_db: f64) -> Coefs {
        let f0 = f0.clamp(1.0, fs * 0.49);
        let q = q.max(0.025);
        let w0 = 2.0 * PI * f0 / fs;
        let (sn, cs) = (w0.sin(), w0.cos());
        let alpha = sn / (2.0 * q);
        let a = 10f64.powf(gain_db / 40.0);
        let (b0, b1, b2, a0, a1, a2) = match kind {
            FilterKind::Peaking => (
                1.0 + alpha * a,
                -2.0 * cs,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cs,
                1.0 - alpha / a,
            ),
            FilterKind::LowShelf => {
                let k = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cs + k),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cs),
                    a * ((a + 1.0) - (a - 1.0) * cs - k),
                    (a + 1.0) + (a - 1.0) * cs + k,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cs),
                    (a + 1.0) + (a - 1.0) * cs - k,
                )
            }
            FilterKind::HighShelf => {
                let k = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cs + k),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cs),
                    a * ((a + 1.0) + (a - 1.0) * cs - k),
                    (a + 1.0) - (a - 1.0) * cs + k,
                    2.0 * ((a - 1.0) - (a + 1.0) * cs),
                    (a + 1.0) - (a - 1.0) * cs - k,
                )
            }
            FilterKind::LowPass => (
                (1.0 - cs) / 2.0,
                1.0 - cs,
                (1.0 - cs) / 2.0,
                1.0 + alpha,
                -2.0 * cs,
                1.0 - alpha,
            ),
            FilterKind::HighPass => (
                (1.0 + cs) / 2.0,
                -(1.0 + cs),
                (1.0 + cs) / 2.0,
                1.0 + alpha,
                -2.0 * cs,
                1.0 - alpha,
            ),
            FilterKind::Notch => (1.0, -2.0 * cs, 1.0, 1.0 + alpha, -2.0 * cs, 1.0 - alpha),
            FilterKind::BandPass => (alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cs, 1.0 - alpha),
        };
        Coefs {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }

    /// Linear magnitude of the designed filter at `f` Hz.
    pub fn magnitude(&self, f: f64, fs: f64) -> f64 {
        let w = 2.0 * PI * f / fs;
        // H(e^jw) = (b0 + b1 z^-1 + b2 z^-2) / (1 + a1 z^-1 + a2 z^-2)
        let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
        let nr = self.b0 + self.b1 * c1 + self.b2 * c2;
        let ni = -(self.b1 * s1 + self.b2 * s2);
        let dr = 1.0 + self.a1 * c1 + self.a2 * c2;
        let di = -(self.a1 * s1 + self.a2 * s2);
        ((nr * nr + ni * ni) / (dr * dr + di * di).max(1e-300)).sqrt()
    }

    pub fn magnitude_db(&self, f: f64, fs: f64) -> f64 {
        20.0 * self.magnitude(f, fs).max(1e-12).log10()
    }
}

/// Filter memory, transposed direct form II.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct State {
    z1: f64,
    z2: f64,
}

impl State {
    #[inline]
    pub fn tick(&mut self, c: &Coefs, x: f64) -> f64 {
        let y = c.b0 * x + self.z1;
        self.z1 = c.b1 * x - c.a1 * y + self.z2;
        self.z2 = c.b2 * x - c.a2 * y;
        y
    }

    /// Clears values too small to hear, which would otherwise decay into slow denormals.
    #[inline]
    pub fn flush(&mut self) {
        if self.z1.abs() < 1e-25 {
            self.z1 = 0.0;
        }
        if self.z2.abs() < 1e-25 {
            self.z2 = 0.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The analogue prototype the cookbook starts from, evaluated at the bilinear
    /// transform's prewarped frequency: the digital filter matches it exactly.
    fn analytic(kind: FilterKind, fs: f64, f0: f64, q: f64, gain_db: f64, f: f64) -> f64 {
        let w = (PI * f / fs).tan() / (PI * f0 / fs).tan();
        let s = (0.0, w); // s = jW
        let a = 10f64.powf(gain_db / 40.0);
        // complex helpers on (re, im)
        let mul = |x: (f64, f64), y: (f64, f64)| (x.0 * y.0 - x.1 * y.1, x.0 * y.1 + x.1 * y.0);
        let add = |x: (f64, f64), y: (f64, f64)| (x.0 + y.0, x.1 + y.1);
        let sc = |k: f64, x: (f64, f64)| (k * x.0, k * x.1);
        let abs = |x: (f64, f64)| (x.0 * x.0 + x.1 * x.1).sqrt();
        let s2 = mul(s, s);
        let one = (1.0, 0.0);
        let den_std = add(add(s2, sc(1.0 / q, s)), one);
        let (num, den) = match kind {
            FilterKind::LowPass => (one, den_std),
            FilterKind::HighPass => (s2, den_std),
            FilterKind::BandPass => (sc(1.0 / q, s), den_std),
            FilterKind::Notch => (add(s2, one), den_std),
            FilterKind::Peaking => (
                add(add(s2, sc(a / q, s)), one),
                add(add(s2, sc(1.0 / (a * q), s)), one),
            ),
            FilterKind::LowShelf => (
                sc(a, add(add(s2, sc(a.sqrt() / q, s)), (a, 0.0))),
                add(add(sc(a, s2), sc(a.sqrt() / q, s)), one),
            ),
            FilterKind::HighShelf => (
                sc(a, add(add(sc(a, s2), sc(a.sqrt() / q, s)), one)),
                add(add(s2, sc(a.sqrt() / q, s)), (a, 0.0)),
            ),
        };
        abs(num) / abs(den)
    }

    /// Runs a sine through the filter and measures the steady-state gain.
    fn measured(c: &Coefs, fs: f64, f: f64) -> f64 {
        let mut st = State::default();
        let n = (fs * 0.5) as usize;
        let settle = (fs * 0.25) as usize;
        let (mut e_in, mut e_out) = (0.0, 0.0);
        for i in 0..n {
            let x = (2.0 * PI * f * i as f64 / fs).sin();
            let y = st.tick(c, x);
            if i >= settle {
                e_in += x * x;
                e_out += y * y;
            }
        }
        (e_out / e_in).sqrt()
    }

    const KINDS: [FilterKind; 7] = [
        FilterKind::Peaking,
        FilterKind::LowShelf,
        FilterKind::HighShelf,
        FilterKind::LowPass,
        FilterKind::HighPass,
        FilterKind::Notch,
        FilterKind::BandPass,
    ];

    #[test]
    fn response_matches_analogue_prototype() {
        let fs = 48000.0;
        for kind in KINDS {
            for &(f0, q, g) in &[(100.0, 0.7, 6.0), (1000.0, 2.0, -9.0), (8000.0, 0.5, 12.0)] {
                let c = Coefs::design(kind, fs, f0, q, g);
                for &f in &[30.0, 200.0, 1000.0, 3000.0, 12000.0, 20000.0] {
                    let want = analytic(kind, fs, f0, q, g, f);
                    let got = c.magnitude(f, fs);
                    assert!(
                        (want - got).abs() <= 1e-9 * want.max(1.0) + 1e-9,
                        "{:?} f0={} f={}: {} vs {}",
                        kind,
                        f0,
                        f,
                        got,
                        want
                    );
                }
            }
        }
    }

    #[test]
    fn known_values_at_centre() {
        let fs = 44100.0;
        let c = Coefs::design(FilterKind::Peaking, fs, 1000.0, 1.0, 6.0);
        assert!((c.magnitude_db(1000.0, fs) - 6.0).abs() < 1e-9);
        let c = Coefs::design(FilterKind::LowShelf, fs, 200.0, 0.707, 8.0);
        assert!((c.magnitude_db(200.0, fs) - 4.0).abs() < 1e-9); // half the gain at f0
        assert!((c.magnitude_db(10.0, fs) - 8.0).abs() < 0.05);
        let c = Coefs::design(FilterKind::HighShelf, fs, 5000.0, 0.707, -6.0);
        assert!((c.magnitude_db(5000.0, fs) + 3.0).abs() < 1e-9);
        let c = Coefs::design(FilterKind::LowPass, fs, 1000.0, 2.0, 0.0);
        assert!((c.magnitude(1000.0, fs) - 2.0).abs() < 1e-9); // |H(w0)| = Q
        let c = Coefs::design(FilterKind::Notch, fs, 1000.0, 2.0, 0.0);
        assert!(c.magnitude(1000.0, fs) < 1e-9);
        let c = Coefs::design(FilterKind::BandPass, fs, 1000.0, 2.0, 0.0);
        assert!((c.magnitude(1000.0, fs) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn running_filter_matches_design() {
        let fs = 48000.0;
        for kind in KINDS {
            let c = Coefs::design(kind, fs, 1500.0, 1.2, 7.0);
            for &f in &[250.0, 1500.0, 6000.0] {
                let want = c.magnitude(f, fs);
                if want < 0.01 {
                    continue; // deep notch: amplitude too small to compare in dB
                }
                let got = measured(&c, fs, f);
                let err_db = 20.0 * (got / want).log10();
                assert!(
                    err_db.abs() < 0.05,
                    "{:?} at {} Hz: {:.3} dB off",
                    kind,
                    f,
                    err_db
                );
            }
        }
    }

    #[test]
    fn extreme_settings_stay_finite() {
        let c = Coefs::design(FilterKind::Peaking, 48000.0, 30000.0, 0.0, 30.0);
        let mut st = State::default();
        for i in 0..10000 {
            let y = st.tick(&c, if i == 0 { 1.0 } else { 0.0 });
            assert!(y.is_finite());
        }
    }
}

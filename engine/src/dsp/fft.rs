//! A small complex type and an in-place radix-2 FFT for designing the tone match and for
//! the self-test's measurements, plus a planned single-precision FFT (complex and real)
//! that the real-time partitioned convolver uses.

use std::f64::consts::PI;
use std::ops::{Add, AddAssign, Mul, Sub};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Complex {
    pub re: f64,
    pub im: f64,
}

impl Complex {
    pub const ONE: Complex = Complex { re: 1.0, im: 0.0 };
    pub fn new(re: f64, im: f64) -> Self {
        Complex { re, im }
    }
    pub fn polar(r: f64, theta: f64) -> Self {
        Complex {
            re: r * theta.cos(),
            im: r * theta.sin(),
        }
    }
    pub fn norm_sqr(self) -> f64 {
        self.re * self.re + self.im * self.im
    }
}

impl Add for Complex {
    type Output = Complex;
    fn add(self, o: Complex) -> Complex {
        Complex::new(self.re + o.re, self.im + o.im)
    }
}
impl AddAssign for Complex {
    fn add_assign(&mut self, o: Complex) {
        self.re += o.re;
        self.im += o.im;
    }
}
impl Sub for Complex {
    type Output = Complex;
    fn sub(self, o: Complex) -> Complex {
        Complex::new(self.re - o.re, self.im - o.im)
    }
}
impl Mul for Complex {
    type Output = Complex;
    fn mul(self, o: Complex) -> Complex {
        Complex::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }
}

/// In-place FFT; the length must be a power of two. The inverse is scaled by 1/n.
pub fn fft(a: &mut [Complex], inverse: bool) {
    let n = a.len();
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            a.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = 2.0 * PI / len as f64 * if inverse { 1.0 } else { -1.0 };
        let wl = Complex::polar(1.0, ang);
        let mut i = 0;
        while i < n {
            let mut w = Complex::ONE;
            for k in 0..len / 2 {
                let u = a[i + k];
                let v = a[i + k + len / 2] * w;
                a[i + k] = u + v;
                a[i + k + len / 2] = u - v;
                w = w * wl;
            }
            i += len;
        }
        len <<= 1;
    }
    if inverse {
        let inv = 1.0 / n as f64;
        for x in a.iter_mut() {
            x.re *= inv;
            x.im *= inv;
        }
    }
}

/// A single-precision complex number for the real-time FFT below.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct C32 {
    pub re: f32,
    pub im: f32,
}

impl C32 {
    #[inline]
    pub fn new(re: f32, im: f32) -> Self {
        C32 { re, im }
    }
    #[inline]
    fn mul(self, o: C32) -> C32 {
        C32::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }
    #[inline]
    fn conj(self) -> C32 {
        C32::new(self.re, -self.im)
    }
}

/// A planned single-precision complex FFT: twiddles and the bit-reversal permutation are
/// computed once, so a transform does no allocation and no trigonometry.
pub struct FftPlan {
    n: usize,
    twiddles: Vec<C32>, // e^{-2 pi i k / n}, k < n/2
    bitrev: Vec<u32>,
}

impl FftPlan {
    /// `n` must be a power of two, at least 2.
    pub fn new(n: usize) -> FftPlan {
        assert!(
            n >= 2 && n.is_power_of_two(),
            "FFT size must be a power of two"
        );
        let twiddles = (0..n / 2)
            .map(|k| {
                let a = -2.0 * PI * k as f64 / n as f64;
                C32::new(a.cos() as f32, a.sin() as f32)
            })
            .collect();
        let bits = n.trailing_zeros();
        let bitrev = (0..n as u32)
            .map(|i| i.reverse_bits() >> (32 - bits))
            .collect();
        FftPlan {
            n,
            twiddles,
            bitrev,
        }
    }

    /// In-place transform of `a` (length `n`). The inverse is not scaled.
    pub fn process(&self, a: &mut [C32], inverse: bool) {
        let n = self.n;
        let a = &mut a[..n];
        for (i, &r) in self.bitrev.iter().enumerate().take(n) {
            let j = r as usize;
            if i < j {
                a.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let half = len / 2;
            let step = n / len;
            let mut i = 0;
            while i < n {
                for k in 0..half {
                    let mut w = self.twiddles[k * step];
                    if inverse {
                        w = w.conj();
                    }
                    let u = a[i + k];
                    let v = a[i + k + half].mul(w);
                    a[i + k] = C32::new(u.re + v.re, u.im + v.im);
                    a[i + k + half] = C32::new(u.re - v.re, u.im - v.im);
                }
                i += len;
            }
            len <<= 1;
        }
    }
}

/// A planned FFT of real signals of length `n`, done as one complex FFT of length `n/2`.
/// The spectrum has `n/2 + 1` bins. `inverse` is scaled by 1/n, so a round trip returns
/// the input. Allocation-free after `new`.
pub struct RealFft {
    n: usize,
    half: FftPlan,
    post: Vec<C32>, // e^{-2 pi i k / n}, k <= n/2
    scratch: Vec<C32>,
}

impl RealFft {
    /// `n` must be a power of two, at least 4.
    pub fn new(n: usize) -> RealFft {
        assert!(
            n >= 4 && n.is_power_of_two(),
            "real FFT size must be a power of two >= 4"
        );
        let post = (0..=n / 2)
            .map(|k| {
                let a = -2.0 * PI * k as f64 / n as f64;
                C32::new(a.cos() as f32, a.sin() as f32)
            })
            .collect();
        RealFft {
            n,
            half: FftPlan::new(n / 2),
            post,
            scratch: vec![C32::default(); n / 2],
        }
    }

    /// `input` has `n` samples; `out` receives `n/2 + 1` bins.
    pub fn forward(&mut self, input: &[f32], out: &mut [C32]) {
        let m = self.n / 2;
        let z = &mut self.scratch;
        for k in 0..m {
            z[k] = C32::new(input[2 * k], input[2 * k + 1]);
        }
        self.half.process(z, false);
        for k in 0..=m {
            let zk = z[k % m];
            let zc = z[(m - k) % m].conj();
            let fe = C32::new(0.5 * (zk.re + zc.re), 0.5 * (zk.im + zc.im));
            // (zk - zc) / 2i
            let d = C32::new(zk.re - zc.re, zk.im - zc.im);
            let fo = C32::new(0.5 * d.im, -0.5 * d.re);
            let t = self.post[k].mul(fo);
            out[k] = C32::new(fe.re + t.re, fe.im + t.im);
        }
    }

    /// `spec` has `n/2 + 1` bins; `out` receives `n` samples.
    pub fn inverse(&mut self, spec: &[C32], out: &mut [f32]) {
        let m = self.n / 2;
        let z = &mut self.scratch;
        for k in 0..m {
            let xk = spec[k];
            let xc = spec[m - k].conj();
            let fe = C32::new(0.5 * (xk.re + xc.re), 0.5 * (xk.im + xc.im));
            let d = C32::new(0.5 * (xk.re - xc.re), 0.5 * (xk.im - xc.im));
            let fo = d.mul(self.post[k].conj());
            // fe + i fo
            z[k] = C32::new(fe.re - fo.im, fe.im + fo.re);
        }
        self.half.process(z, true);
        let scale = 1.0 / m as f32;
        for k in 0..m {
            out[2 * k] = z[k].re * scale;
            out[2 * k + 1] = z[k].im * scale;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dft(x: &[f64]) -> Vec<Complex> {
        let n = x.len();
        (0..n)
            .map(|k| {
                let mut acc = Complex::default();
                for (t, &v) in x.iter().enumerate() {
                    acc += Complex::polar(v, -2.0 * PI * (k * t) as f64 / n as f64);
                }
                acc
            })
            .collect()
    }

    #[test]
    fn f64_fft_matches_dft() {
        let mut rng = crate::dsp::Rng::new(3);
        let x: Vec<f64> = (0..64).map(|_| rng.signed()).collect();
        let want = dft(&x);
        let mut a: Vec<Complex> = x.iter().map(|&v| Complex::new(v, 0.0)).collect();
        fft(&mut a, false);
        for k in 0..64 {
            assert!((a[k] - want[k]).norm_sqr() < 1e-18);
        }
        fft(&mut a, true);
        for t in 0..64 {
            assert!((a[t].re - x[t]).abs() < 1e-12 && a[t].im.abs() < 1e-12);
        }
    }

    #[test]
    fn planned_complex_fft_matches_dft() {
        let mut rng = crate::dsp::Rng::new(5);
        for &n in &[2usize, 8, 256] {
            let x: Vec<f64> = (0..n).map(|_| rng.signed()).collect();
            let want = dft(&x);
            let plan = FftPlan::new(n);
            let mut a: Vec<C32> = x.iter().map(|&v| C32::new(v as f32, 0.0)).collect();
            plan.process(&mut a, false);
            for k in 0..n {
                assert!((a[k].re as f64 - want[k].re).abs() < 1e-4 * n as f64);
                assert!((a[k].im as f64 - want[k].im).abs() < 1e-4 * n as f64);
            }
        }
    }

    #[test]
    fn real_fft_matches_dft_and_round_trips() {
        let mut rng = crate::dsp::Rng::new(9);
        for &n in &[4usize, 16, 512] {
            let x: Vec<f32> = (0..n).map(|_| rng.signed() as f32).collect();
            let want = dft(&x.iter().map(|&v| v as f64).collect::<Vec<_>>());
            let mut r = RealFft::new(n);
            let mut spec = vec![C32::default(); n / 2 + 1];
            r.forward(&x, &mut spec);
            for k in 0..=n / 2 {
                assert!(
                    (spec[k].re as f64 - want[k].re).abs() < 1e-4 * n as f64,
                    "n {} bin {}",
                    n,
                    k
                );
                assert!(
                    (spec[k].im as f64 - want[k].im).abs() < 1e-4 * n as f64,
                    "n {} bin {}",
                    n,
                    k
                );
            }
            let mut back = vec![0f32; n];
            r.inverse(&spec, &mut back);
            for t in 0..n {
                assert!((back[t] - x[t]).abs() < 1e-5, "n {} sample {}", n, t);
            }
        }
    }
}

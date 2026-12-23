//! Spectrum analysis of what actually leaves the processing chain. The audio thread copies
//! the mono sum of its output into a fixed ring of atomics (no locks, no allocation); the
//! control side takes the latest 8192 samples, applies a Hann window and an FFT and
//! returns 64 log-spaced bands in dB relative to a full-scale sine.

use crate::dsp::fft::{fft, Complex};
use std::f64::consts::PI;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

pub const TAP_LEN: usize = 8192;
pub const FFT_LEN: usize = 8192;
pub const BANDS: usize = 64;
pub const FLOOR_DB: f32 = -120.0;
const LOW_HZ: f64 = 20.0;
const HIGH_HZ: f64 = 20000.0;

/// Written only by the audio thread; read by anyone.
pub struct SpectrumTap {
    buf: Box<[AtomicU32]>,
    write: AtomicUsize,
}

impl Default for SpectrumTap {
    fn default() -> Self {
        SpectrumTap {
            buf: (0..TAP_LEN).map(|_| AtomicU32::new(0)).collect(),
            write: AtomicUsize::new(0),
        }
    }
}

impl SpectrumTap {
    /// Audio side: appends the mono sum of a block of interleaved stereo.
    pub fn push_stereo(&self, stereo: &[f32], frames: usize) {
        let mut w = self.write.load(Ordering::Relaxed);
        for i in 0..frames {
            let v = 0.5 * (stereo[2 * i] + stereo[2 * i + 1]);
            self.buf[w % TAP_LEN].store(v.to_bits(), Ordering::Relaxed);
            w = w.wrapping_add(1);
        }
        self.write.store(w, Ordering::Release);
    }

    /// Total samples written so far.
    pub fn written(&self) -> usize {
        self.write.load(Ordering::Acquire)
    }

    /// Control side: copies the newest `out.len()` samples (oldest first). Samples the
    /// audio thread overwrites during the copy make that one frame slightly mixed, never
    /// invalid.
    pub fn snapshot(&self, out: &mut [f32]) {
        let w = self.write.load(Ordering::Acquire);
        let n = out.len().min(TAP_LEN);
        for (i, o) in out.iter_mut().take(n).enumerate() {
            let idx = w.wrapping_sub(n).wrapping_add(i);
            *o = f32::from_bits(self.buf[idx % TAP_LEN].load(Ordering::Relaxed));
        }
    }
}

/// Band layout and work buffers for one sample rate.
pub struct SpectrumAnalyzer {
    rate: u32,
    window: Vec<f64>,
    work: Vec<Complex>,
    samples: Vec<f32>,
    /// Inclusive FFT bin range per band.
    ranges: Vec<(usize, usize)>,
}

impl SpectrumAnalyzer {
    pub fn new(rate: u32) -> Self {
        let window = (0..FFT_LEN)
            .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / FFT_LEN as f64).cos())
            .collect();
        let (ranges, _) = band_layout(rate as f64);
        SpectrumAnalyzer {
            rate,
            window,
            work: vec![Complex::default(); FFT_LEN],
            samples: vec![0.0; FFT_LEN],
            ranges,
        }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Band levels of the tap's newest samples.
    pub fn analyze_tap(&mut self, tap: &SpectrumTap) -> Vec<f32> {
        let mut s = std::mem::take(&mut self.samples);
        tap.snapshot(&mut s);
        let out = self.analyze(&s);
        self.samples = s;
        out
    }

    /// Band levels (dB re a full-scale sine) of `FFT_LEN` samples. Each band reports its
    /// strongest bin; bands narrower than one bin report the bin under their centre.
    pub fn analyze(&mut self, samples: &[f32]) -> Vec<f32> {
        for (i, w) in self.work.iter_mut().enumerate() {
            let v = samples.get(i).copied().unwrap_or(0.0) as f64;
            *w = Complex::new(if v.is_finite() { v } else { 0.0 } * self.window[i], 0.0);
        }
        fft(&mut self.work, false);
        // A full-scale sine gives |X| = N/4 through a Hann window.
        let full = FFT_LEN as f64 / 4.0;
        self.ranges
            .iter()
            .map(|&(a, b)| {
                let peak = self.work[a..=b]
                    .iter()
                    .map(|c| c.norm_sqr())
                    .fold(0.0, f64::max)
                    .sqrt();
                (20.0 * (peak / full).max(1e-12).log10()).max(FLOOR_DB as f64) as f32
            })
            .collect()
    }
}

/// 64 bands spaced evenly on a log scale from 20 Hz to 20 kHz (or Nyquist).
pub fn band_layout(rate: f64) -> (Vec<(usize, usize)>, Vec<f64>) {
    let top = HIGH_HZ.min(rate * 0.5 * 0.999);
    let bin_hz = rate / FFT_LEN as f64;
    let max_bin = FFT_LEN / 2;
    let edge = |k: usize| LOW_HZ * (top / LOW_HZ).powf(k as f64 / BANDS as f64);
    let mut ranges = Vec::with_capacity(BANDS);
    let mut centres = Vec::with_capacity(BANDS);
    for k in 0..BANDS {
        let (lo, hi) = (edge(k), edge(k + 1));
        let c = (lo * hi).sqrt();
        let a = (lo / bin_hz).ceil() as usize;
        let b = ((hi / bin_hz).floor() as usize).min(max_bin);
        let range = if a <= b {
            (a.max(1), b.max(1))
        } else {
            let m = ((c / bin_hz).round() as usize).clamp(1, max_bin);
            (m, m)
        };
        ranges.push(range);
        centres.push(c);
    }
    (ranges, centres)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_scale_sine_reads_zero_db_in_its_band() {
        let rate = 48000;
        let mut a = SpectrumAnalyzer::new(rate);
        let f = 1000.0;
        let s: Vec<f32> = (0..FFT_LEN)
            .map(|i| (2.0 * PI * f * i as f64 / rate as f64).sin() as f32)
            .collect();
        let bands = a.analyze(&s);
        assert_eq!(bands.len(), BANDS);
        let (k, top) =
            bands.iter().enumerate().fold(
                (0, f32::MIN),
                |acc, (i, v)| if *v > acc.1 { (i, *v) } else { acc },
            );
        assert!(top > -1.5 && top <= 0.1, "{}", top); // Hann scalloping is at most 1.42 dB
        let c = band_layout(rate as f64).1;
        let edge = |k: usize| 20.0 * (20000f64 / 20.0).powf(k as f64 / BANDS as f64);
        assert!(
            edge(k) <= f && f <= edge(k + 1),
            "band {} centre {}",
            k,
            c[k]
        );
        // far bands are deep down (window leakage only)
        assert!(bands[0] < -80.0 && bands[BANDS - 1] < -80.0);
    }

    #[test]
    fn silence_reads_floor() {
        let mut a = SpectrumAnalyzer::new(44100);
        assert!(a
            .analyze(&vec![0.0; FFT_LEN])
            .iter()
            .all(|v| *v == FLOOR_DB));
    }

    #[test]
    fn tap_keeps_the_newest_samples_in_order() {
        let tap = SpectrumTap::default();
        let mut block = vec![0f32; 2 * 3000];
        let mut next = 0.0f32;
        for _ in 0..5 {
            for i in 0..3000 {
                block[2 * i] = next;
                block[2 * i + 1] = next;
                next += 1.0;
            }
            tap.push_stereo(&block, 3000);
        }
        let mut out = vec![0f32; 100];
        tap.snapshot(&mut out);
        for (i, v) in out.iter().enumerate() {
            assert_eq!(*v, (15000 - 100 + i) as f32);
        }
        assert_eq!(tap.written(), 15000);
    }

    #[test]
    fn bands_cover_the_spectrum_in_order() {
        for rate in [44100.0, 48000.0, 96000.0, 32000.0] {
            let (r, c) = band_layout(rate);
            assert_eq!(r.len(), BANDS);
            for w in c.windows(2) {
                assert!(w[1] > w[0]);
            }
            for &(a, b) in &r {
                assert!(a >= 1 && a <= b && b <= FFT_LEN / 2);
            }
        }
    }
}

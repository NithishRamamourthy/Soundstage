//! Makes the binaural path sound like plain playback.
//!
//! A stereo signal sent to two front speakers through a dummy-head HRTF comes out with a
//! different magnitude response, and about 4 dB quieter, than the same signal played
//! straight to the headphones. This builds one correction filter from the loaded HRIR set:
//! measure what the front pair does to a flat signal, invert that magnitude (smoothed and
//! limited), and normalise the level. It is applied to both ears equally, so the
//! interaural cues that place sound outside the head are left alone.

use super::fft::{fft, Complex};
use super::hrtf_set::HrtfSet;
use super::SpeakerLayout;
use std::f64::consts::PI;

pub struct TimbreMatch {
    /// Symmetric FIR, even length; its centre is the latency.
    pub taps: Vec<f32>,
    hist_l: Vec<f32>,
    hist_r: Vec<f32>,
    pos: usize,
}

impl TimbreMatch {
    pub fn reset(&mut self) {
        self.hist_l.fill(0.0);
        self.hist_r.fill(0.0);
        self.pos = 0;
    }

    /// Filters a stereo block in place.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32], frames: usize) {
        let n = self.taps.len();
        if n == 0 {
            return;
        }
        for i in 0..frames {
            self.hist_l[self.pos] = left[i];
            self.hist_r[self.pos] = right[i];
            let (mut sl, mut sr) = (0f32, 0f32);
            // Taps run backwards through the history from the newest sample; split the
            // circular walk into two straight runs so the compiler can vectorise them.
            let newest = self.pos;
            let first = newest + 1; // taps[0..first] pair with hist[newest..=0]
            for k in 0..first.min(n) {
                let idx = newest - k;
                let g = self.taps[k];
                sl += g * self.hist_l[idx];
                sr += g * self.hist_r[idx];
            }
            for k in first..n {
                let idx = n + newest - k;
                let g = self.taps[k];
                sl += g * self.hist_l[idx];
                sr += g * self.hist_r[idx];
            }
            left[i] = sl;
            right[i] = sr;
            self.pos += 1;
            if self.pos == n {
                self.pos = 0;
            }
        }
    }

    /// Builds the correction for a layout, using the front pair as the reference.
    pub fn build(set: &HrtfSet, layout: &SpeakerLayout, speaker_gain: f64, sample_rate: u32) -> TimbreMatch {
        const ANALYSIS: usize = 2048;
        const FIR_LENGTH: usize = 512;
        let sr = sample_rate as f64;
        let mut sum = vec![0f64; ANALYSIS];
        let mut used = 0;
        let mut h_l = vec![0f32; set.taps];
        let mut h_r = vec![0f32; set.taps];
        for sp in 0..layout.count() {
            if layout.is_lfe[sp] {
                continue;
            }
            let (az, el) = (layout.azimuth[sp], layout.elevation[sp]);
            // Only the front pair carries a plain stereo signal.
            if az.abs() > 45.0 {
                continue;
            }
            let (dl, dr) = set.interpolate(az, el, &mut h_l, &mut h_r);
            used += 1;
            let mut fl = vec![Complex::default(); ANALYSIS];
            let mut fr = vec![Complex::default(); ANALYSIS];
            // The stored responses are time-reversed; flip them back.
            for t in 0..set.taps.min(ANALYSIS) {
                fl[t] = Complex::new(h_l[set.taps - 1 - t] as f64, 0.0);
                fr[t] = Complex::new(h_r[set.taps - 1 - t] as f64, 0.0);
            }
            fft(&mut fl, false);
            fft(&mut fr, false);
            let (shift_l, shift_r) = (dl + 2.0, dr + 2.0); // MIN_DELAY in the renderer
            for k in 0..ANALYSIS {
                let w = -2.0 * PI * k as f64 / ANALYSIS as f64;
                // A stereo signal carries different audio in each channel, so the two ears
                // are summed coherently per speaker and incoherently across speakers.
                let mono = fl[k] * Complex::polar(1.0, w * shift_l) + fr[k] * Complex::polar(1.0, w * shift_r);
                sum[k] += mono.norm_sqr();
            }
        }
        if used == 0 {
            return TimbreMatch { taps: Vec::new(), hist_l: Vec::new(), hist_r: Vec::new(), pos: 0 };
        }

        // What a flat signal looks like after the front pair and the speaker gain. A stereo
        // input carries two independent channels, so halve the mono sum.
        let half = ANALYSIS / 2;
        let power: Vec<f64> = (0..=half).map(|k| sum[k] * 0.5 * speaker_gain * speaker_gain).collect();
        // Smooth before inverting: a dummy-head response has deep, narrow notches.
        let smoothed = smooth(&power, sr, ANALYSIS);
        let mean = (smoothed.iter().sum::<f64>() / (half + 1) as f64).max(1e-12);

        // Limit the correction to +-9 dB around the average.
        let corr: Vec<f64> = smoothed
            .iter()
            .map(|&s| {
                let db = (10.0 * (s.max(1e-12) / mean).log10()).clamp(-9.0, 9.0);
                10f64.powf(-db / 20.0)
            })
            .collect();

        // Frequency-sampled linear-phase FIR: a real, symmetric spectrum.
        let mut spec = vec![Complex::default(); FIR_LENGTH];
        for (k, s) in spec.iter_mut().enumerate() {
            let mirror = if k <= FIR_LENGTH / 2 { k } else { FIR_LENGTH - k };
            let bin = mirror as f64 / FIR_LENGTH as f64 * ANALYSIS as f64;
            let b0 = bin.floor() as usize;
            let b1 = (b0 + 1).min(half);
            let t = bin - b0 as f64;
            let c = corr[b0.min(half)] * (1.0 - t) + corr[b1] * t;
            *s = Complex::new(c, 0.0);
        }
        fft(&mut spec, true);

        // Rotate so the response is centred, then window it to stop it ringing.
        let mut taps = vec![0f32; FIR_LENGTH];
        for (k, tap) in taps.iter_mut().enumerate() {
            let v = spec[(k + FIR_LENGTH / 2) % FIR_LENGTH].re;
            let win = 0.5 - 0.5 * (2.0 * PI * k as f64 / (FIR_LENGTH - 1) as f64).cos();
            *tap = (v * win) as f32;
        }

        // Normalise so a flat input comes out at the level it went in.
        let mut check = vec![Complex::default(); ANALYSIS];
        for k in 0..FIR_LENGTH {
            check[k] = Complex::new(taps[k] as f64, 0.0);
        }
        fft(&mut check, false);
        let mut out_power = 0.0;
        for k in 0..=half {
            out_power += power[k] * check[k].norm_sqr();
        }
        let out_power = (out_power / (half + 1) as f64).max(1e-12);
        let gain = 1.0 / out_power.sqrt();
        for t in taps.iter_mut() {
            *t = (*t as f64 * gain) as f32;
        }
        TimbreMatch { hist_l: vec![0.0; taps.len()], hist_r: vec![0.0; taps.len()], taps, pos: 0 }
    }
}

/// Fractional-octave power smoothing (1/6 octave).
fn smooth(p: &[f64], sample_rate: f64, analysis: usize) -> Vec<f64> {
    let half = analysis / 2;
    let ratio = 2f64.powf(1.0 / 12.0); // half a 1/6-octave window each side
    (0..=half)
        .map(|k| {
            let f = (k.max(1)) as f64 * sample_rate / analysis as f64;
            let lo = ((f / ratio * analysis as f64 / sample_rate) as usize).min(half);
            let hi = ((f * ratio * analysis as f64 / sample_rate) as usize).min(half).max(lo);
            p[lo..=hi].iter().sum::<f64>() / (hi - lo + 1) as f64
        })
        .collect()
}

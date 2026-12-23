//! Makes the binaural path sound like plain playback.
//!
//! A stereo signal sent to two front speakers through a dummy-head HRTF comes out with a
//! different magnitude response, and about 4 dB quieter, than the same signal played
//! straight to the headphones. This builds one correction filter from the loaded HRIR set:
//! measure what the front pair does to a flat signal, invert that magnitude (smoothed and
//! limited), and normalise the level. It is applied to both ears equally, so the
//! interaural cues that place sound outside the head are left alone.

use super::convolve::PartitionedConvolver;
use super::fft::{fft, Complex};
use super::hrtf_set::HrtfSet;
use super::SpeakerLayout;
use std::f64::consts::PI;

/// Partition size for the correction's convolution. The first partition runs directly in
/// the time domain, so the partitioned path adds no latency over the plain FIR (whose
/// own latency is its centre, `taps.len() / 2`). See `--bench` for the measured saving.
const BLOCK: usize = 64;

pub struct TimbreMatch {
    /// Symmetric FIR, even length; its centre is the latency. Empty when the layout has
    /// no front pair to match against.
    pub taps: Vec<f32>,
    conv_l: Option<PartitionedConvolver>,
    conv_r: Option<PartitionedConvolver>,
}

impl TimbreMatch {
    fn from_taps(taps: Vec<f32>) -> TimbreMatch {
        let (conv_l, conv_r) = if taps.is_empty() {
            (None, None)
        } else {
            (
                Some(PartitionedConvolver::zero_latency(&taps, BLOCK)),
                Some(PartitionedConvolver::zero_latency(&taps, BLOCK)),
            )
        };
        TimbreMatch {
            taps,
            conv_l,
            conv_r,
        }
    }

    /// Delay the correction adds, in samples: the centre of its symmetric FIR (0 when
    /// there is nothing to correct).
    pub fn latency(&self) -> usize {
        self.taps.len() / 2
    }

    pub fn reset(&mut self) {
        if let (Some(l), Some(r)) = (self.conv_l.as_mut(), self.conv_r.as_mut()) {
            l.reset();
            r.reset();
        }
    }

    /// Filters a stereo block in place. Allocation-free.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32], frames: usize) {
        if let (Some(l), Some(r)) = (self.conv_l.as_mut(), self.conv_r.as_mut()) {
            l.process_in_place(&mut left[..frames]);
            r.process_in_place(&mut right[..frames]);
        }
    }

    /// Takes over another correction's input history (when both have the same length),
    /// so that switching to this one mid-stream is seamless apart from the change of
    /// response itself. Returns false if the shapes differ.
    pub fn take_state_from(&mut self, other: &TimbreMatch) -> bool {
        match (
            self.conv_l.as_mut(),
            self.conv_r.as_mut(),
            other.conv_l.as_ref(),
            other.conv_r.as_ref(),
        ) {
            (Some(l), Some(r), Some(ol), Some(or)) => {
                l.copy_state_from(ol) && r.copy_state_from(or)
            }
            _ => false,
        }
    }

    /// Builds the correction for a layout, using the front pair as the reference.
    pub fn build(
        set: &HrtfSet,
        layout: &SpeakerLayout,
        speaker_gain: f64,
        sample_rate: u32,
    ) -> TimbreMatch {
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
                let mono = fl[k] * Complex::polar(1.0, w * shift_l)
                    + fr[k] * Complex::polar(1.0, w * shift_r);
                sum[k] += mono.norm_sqr();
            }
        }
        if used == 0 {
            return TimbreMatch::from_taps(Vec::new());
        }

        // What a flat signal looks like after the front pair and the speaker gain. A stereo
        // input carries two independent channels, so halve the mono sum.
        let half = ANALYSIS / 2;
        let power: Vec<f64> = (0..=half)
            .map(|k| sum[k] * 0.5 * speaker_gain * speaker_gain)
            .collect();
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
            let mirror = if k <= FIR_LENGTH / 2 {
                k
            } else {
                FIR_LENGTH - k
            };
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
        TimbreMatch::from_taps(taps)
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
            let hi = ((f * ratio * analysis as f64 / sample_rate) as usize)
                .min(half)
                .max(lo);
            p[lo..=hi].iter().sum::<f64>() / (hi - lo + 1) as f64
        })
        .collect()
}

//! Measured head-related impulse responses and their interpolation.
//!
//! The bundled data is the MIT Media Lab KEMAR dummy-head set (Gardner & Martin, 1994),
//! diffuse-field equalized, packed by the C# engine's `--pack-hrtf`. On load every
//! response is resampled to the engine rate (up or down) and split into a pure delay
//! (its onset, to a fraction of a sample: the interaural time difference) and a
//! minimum-phase response with the same magnitude; the two are interpolated separately,
//! which avoids the comb filtering of blending responses that arrive at different times
//! or differ in excess phase.

use std::f64::consts::PI;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

static PACK: &[u8] = include_bytes!("../../../src/Soundstage.Engine/Assets/mit_kemar_diffuse.hrir");

struct Ring {
    elevation: f64,
    az: Vec<f64>,       // ascending, 0..180 (right-hand side; the left is mirrored)
    l: Vec<Vec<f32>>,   // aligned, time-reversed responses
    r: Vec<Vec<f32>>,
    delay_l: Vec<f32>,
    delay_r: Vec<f32>,
}

pub struct HrtfSet {
    rings: Vec<Ring>,
    /// Length of every aligned response, in samples at `sample_rate`.
    pub taps: usize,
    pub sample_rate: u32,
}

struct Reader<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.p + n > self.b.len() {
            return Err("The HRTF data is damaged.".into());
        }
        let s = &self.b[self.p..self.p + n];
        self.p += n;
        Ok(s)
    }
    fn u16(&mut self) -> Result<u16, String> {
        let s = self.take(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }
    fn i16(&mut self) -> Result<i16, String> {
        Ok(self.u16()? as i16)
    }
    fn u32(&mut self) -> Result<u32, String> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
}

/// The ear profile built into the engine.
pub const BUILT_IN: &str = "mit-kemar";

/// One ear profile the user can pick.
#[derive(Clone, Debug)]
pub struct ProfileInfo {
    pub id: String,
    pub name: String,
    pub source: String,
    file: Option<String>,
}

static PROFILE_DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

/// Where the extra ear profiles live: the `ear-profiles` folder next to the engine. The
/// self-test points this at the repository's copy instead.
pub fn set_profile_dir(dir: Option<PathBuf>) {
    *PROFILE_DIR.get_or_init(|| Mutex::new(None)).lock().unwrap_or_else(|e| e.into_inner()) = dir;
}

fn profile_dir() -> Option<PathBuf> {
    let set = PROFILE_DIR.get_or_init(|| Mutex::new(None)).lock().unwrap_or_else(|e| e.into_inner()).clone();
    set.or_else(|| std::env::current_exe().ok()?.parent().map(|p| p.join("ear-profiles")))
}

/// The built-in profile, then every profile listed in the folder's `index.json`.
pub fn profiles() -> Vec<ProfileInfo> {
    let mut list = vec![ProfileInfo {
        id: BUILT_IN.into(),
        name: "KEMAR dummy head (MIT)".into(),
        source: "MIT Media Lab, Gardner & Martin, 1994".into(),
        file: None,
    }];
    let Some(dir) = profile_dir() else { return list };
    let Ok(text) = std::fs::read_to_string(dir.join("index.json")) else { return list };
    let Ok(index) = serde_json::from_str::<serde_json::Value>(&text) else { return list };
    for p in index.get("profiles").and_then(|v| v.as_array()).into_iter().flatten() {
        let (Some(id), Some(name), Some(file)) = (
            p.get("id").and_then(|v| v.as_str()),
            p.get("name").and_then(|v| v.as_str()),
            p.get("file").and_then(|v| v.as_str()),
        ) else {
            continue;
        };
        // Only a plain file name inside the folder, never a path out of it.
        let plain = !file.is_empty() && file.ends_with(".hrir") && !file.contains(['/', '\\', ':']) && !file.starts_with('.');
        if !plain || id == BUILT_IN || list.iter().any(|q| q.id == id) {
            continue;
        }
        list.push(ProfileInfo {
            id: id.into(),
            name: name.into(),
            source: p.get("source").and_then(|v| v.as_str()).unwrap_or("").into(),
            file: Some(file.into()),
        });
    }
    list
}

/// The display name of a profile, or of the built-in one if `id` is unknown.
pub fn profile_name(id: &str) -> String {
    let list = profiles();
    list.iter().find(|p| p.id == id).unwrap_or(&list[0]).name.clone()
}

impl HrtfSet {
    /// The built-in set at one sample rate, loaded once and shared.
    pub fn for_rate(sample_rate: u32) -> Result<Arc<HrtfSet>, String> {
        Self::for_profile(BUILT_IN, sample_rate)
    }

    /// A profile's set at one sample rate, loaded once and shared.
    pub fn for_profile(id: &str, sample_rate: u32) -> Result<Arc<HrtfSet>, String> {
        static CACHE: OnceLock<Mutex<Vec<(String, Arc<HrtfSet>)>>> = OnceLock::new();
        let cache = CACHE.get_or_init(|| Mutex::new(Vec::new()));
        let mut list = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, set)) = list.iter().find(|(k, s)| k == id && s.sample_rate == sample_rate) {
            return Ok(set.clone());
        }
        let set = if id == BUILT_IN {
            Self::load(PACK, sample_rate)?
        } else {
            let info = profiles().into_iter().find(|p| p.id == id).ok_or_else(|| format!("ear profile \"{}\" is not installed", id))?;
            let path = profile_dir().ok_or("no ear profile folder")?.join(info.file.unwrap_or_default());
            let bytes = std::fs::read(&path).map_err(|e| format!("cannot read {}: {}", path.display(), e))?;
            Self::load(&bytes, sample_rate)?
        };
        let set = Arc::new(set);
        list.push((id.to_string(), set.clone()));
        Ok(set)
    }

    fn load(bytes: &[u8], sample_rate: u32) -> Result<HrtfSet, String> {
        let mut br = Reader { b: bytes, p: 0 };
        if br.take(4)? != b"SSHR" {
            return Err("Not an HRIR pack.".into());
        }
        if br.u16()? != 1 {
            return Err("Unsupported HRIR pack version.".into());
        }
        let data_rate = br.u32()?;
        let data_taps = br.u16()? as usize;
        let ring_count = br.u16()? as usize;

        let ratio = sample_rate as f64 / data_rate as f64;
        let taps = taps_for_rate(sample_rate);
        let pre_roll = (PRE_ROLL_S * sample_rate as f64).round() as usize;

        let mut rings = Vec::with_capacity(ring_count);
        let mut min_delay = f32::MAX;
        for _ in 0..ring_count {
            let elevation = br.i16()? as f64;
            let n = br.u16()? as usize;
            let mut ring = Ring {
                elevation,
                az: Vec::with_capacity(n),
                l: Vec::with_capacity(n),
                r: Vec::with_capacity(n),
                delay_l: Vec::with_capacity(n),
                delay_r: Vec::with_capacity(n),
            };
            for _ in 0..n {
                ring.az.push(br.u16()? as f64);
                let mut l = vec![0f32; data_taps];
                let mut r = vec![0f32; data_taps];
                for t in 0..data_taps {
                    l[t] = br.i16()? as f32 / 32768.0;
                    r[t] = br.i16()? as f32 / 32768.0;
                }
                let (al, dl) = align(&resample(&l, ratio), taps, pre_roll);
                let (ar, dr) = align(&resample(&r, ratio), taps, pre_roll);
                if !dl.is_finite() || !dr.is_finite() {
                    return Err("The HRTF data has an empty response.".into());
                }
                min_delay = min_delay.min(dl.min(dr));
                ring.l.push(al);
                ring.r.push(ar);
                ring.delay_l.push(dl);
                ring.delay_r.push(dr);
            }
            rings.push(ring);
        }
        if rings.is_empty() {
            return Err("The HRTF data is empty.".into());
        }
        rings.sort_by(|a, b| a.elevation.partial_cmp(&b.elevation).unwrap_or(std::cmp::Ordering::Equal));

        // Normalize so a source straight ahead has unity broadband gain, and make the
        // smallest delay zero.
        let mut level = 0;
        for (i, ring) in rings.iter().enumerate() {
            if ring.elevation.abs() < rings[level].elevation.abs() {
                level = i;
            }
        }
        let energy: f64 = rings[level].l[0].iter().map(|&v| (v * v) as f64).sum();
        let norm = (1.0 / energy.max(1e-12).sqrt()) as f32;
        for ring in rings.iter_mut() {
            for i in 0..ring.az.len() {
                for v in ring.l[i].iter_mut() {
                    *v *= norm;
                }
                for v in ring.r[i].iter_mut() {
                    *v *= norm;
                }
                ring.delay_l[i] -= min_delay;
                ring.delay_r[i] -= min_delay;
            }
        }
        Ok(HrtfSet { rings, taps, sample_rate })
    }

    /// Writes the (time-reversed) left and right responses for a direction in the head's
    /// frame, and returns each ear's delay in samples.
    pub fn interpolate(&self, az_deg: f64, el_deg: f64, h_l: &mut [f32], h_r: &mut [f32]) -> (f64, f64) {
        let az_deg = az_deg - 360.0 * (az_deg / 360.0).round();
        let mirrored = az_deg < 0.0;
        let a = az_deg.abs();
        let last = self.rings.len() - 1;
        let el = el_deg.clamp(self.rings[0].elevation, self.rings[last].elevation);
        let mut r0 = 0;
        while r0 + 1 < last && self.rings[r0 + 1].elevation <= el {
            r0 += 1;
        }
        let r1 = (r0 + 1).min(last);
        let fe = if r1 == r0 {
            0.0
        } else {
            ((el - self.rings[r0].elevation) / (self.rings[r1].elevation - self.rings[r0].elevation)).clamp(0.0, 1.0)
        };
        h_l[..self.taps].fill(0.0);
        h_r[..self.taps].fill(0.0);
        let mut d = (0.0, 0.0);
        self.add_ring(&self.rings[r0], a, mirrored, (1.0 - fe) as f32, h_l, h_r, &mut d);
        if fe > 1e-6 {
            self.add_ring(&self.rings[r1], a, mirrored, fe as f32, h_l, h_r, &mut d);
        }
        d
    }

    #[allow(clippy::too_many_arguments)]
    fn add_ring(&self, ring: &Ring, a: f64, mirrored: bool, weight: f32, h_l: &mut [f32], h_r: &mut [f32], d: &mut (f64, f64)) {
        let n = ring.az.len();
        if n == 1 {
            self.add(ring, 0, mirrored, weight, h_l, h_r, d);
            return;
        }
        let mut i = 0;
        while i < n - 1 && ring.az[i + 1] <= a {
            i += 1;
        }
        if i == n - 1 {
            // Past the last stored azimuth: the next neighbour is its mirror image on the
            // other side of 180 degrees.
            let span = 2.0 * (180.0 - ring.az[i]);
            if span < 1e-6 {
                self.add(ring, i, mirrored, weight, h_l, h_r, d);
                return;
            }
            let t = ((a - ring.az[i]) / span).clamp(0.0, 1.0) as f32;
            self.add(ring, i, mirrored, weight * (1.0 - t), h_l, h_r, d);
            self.add(ring, i, !mirrored, weight * t, h_l, h_r, d);
        } else {
            let t = ((a - ring.az[i]) / (ring.az[i + 1] - ring.az[i])) as f32;
            self.add(ring, i, mirrored, weight * (1.0 - t), h_l, h_r, d);
            self.add(ring, i + 1, mirrored, weight * t, h_l, h_r, d);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add(&self, ring: &Ring, i: usize, swap: bool, w: f32, h_l: &mut [f32], h_r: &mut [f32], d: &mut (f64, f64)) {
        if w <= 0.0 {
            return;
        }
        let (src_l, src_r) = if swap { (&ring.r[i], &ring.l[i]) } else { (&ring.l[i], &ring.r[i]) };
        for k in 0..self.taps {
            h_l[k] += w * src_l[k];
            h_r[k] += w * src_r[k];
        }
        let w = w as f64;
        d.0 += w * if swap { ring.delay_r[i] } else { ring.delay_l[i] } as f64;
        d.1 += w * if swap { ring.delay_l[i] } else { ring.delay_r[i] } as f64;
    }
}

/// Kept length of every aligned response: about 2.3 ms after the onset, the same at a
/// given engine rate for every profile (so profiles can be swapped while audio runs).
pub const KEEP_S: f64 = 100.0 / 44100.0;
/// Time kept before each response's onset.
const PRE_ROLL_S: f64 = 6.0 / 44100.0;

/// Number of taps of every aligned response at an engine sample rate (a multiple of 8).
pub fn taps_for_rate(sample_rate: u32) -> usize {
    ((KEEP_S * sample_rate as f64).ceil() as usize + 7) / 8 * 8
}

const SINC_HALF: i64 = 16;

/// Hann-windowed sinc kernel; `cutoff` is relative to the output Nyquist frequency.
#[inline]
fn sinc_tap(d: f64, cutoff: f64) -> f64 {
    let half = SINC_HALF as f64 / cutoff;
    if d.abs() >= half {
        return 0.0;
    }
    let x = d * cutoff;
    let sinc = if x.abs() < 1e-9 { 1.0 } else { (PI * x).sin() / (PI * x) };
    let window = 0.5 + 0.5 * (PI * d / half).cos();
    cutoff * sinc * window
}

/// Windowed-sinc resampling of an impulse response by `ratio` (output rate / input
/// rate). Downsampling low-passes at the new Nyquist frequency first, so a 48 kHz set
/// plays correctly on a 44.1 kHz device instead of being read 9% too slow.
fn resample(x: &[f32], ratio: f64) -> Vec<f32> {
    if (ratio - 1.0).abs() < 1e-4 {
        return x.to_vec();
    }
    let cutoff = ratio.min(1.0); // in input-sample units
    let n = (x.len() as f64 * ratio).ceil() as usize;
    let reach = (SINC_HALF as f64 / cutoff).ceil() as i64;
    let mut y = vec![0f32; n];
    for (m, out) in y.iter_mut().enumerate() {
        let t = m as f64 / ratio;
        let c = t.floor() as i64;
        let mut acc = 0.0;
        for k in (c - reach + 1)..=(c + reach) {
            if k < 0 || k >= x.len() as i64 {
                continue;
            }
            acc += x[k as usize] as f64 * sinc_tap(t - k as f64, cutoff);
        }
        // An impulse response keeps its gain: at a higher rate each sample carries less
        // of the impulse, at a lower rate more.
        *out = (acc / ratio) as f32;
    }
    y
}

/// The response's onset in fractional samples: where it first reaches 15% of its peak,
/// with the crossing interpolated between the two samples around it. `None` for an
/// all-zero response.
fn onset(h: &[f32]) -> Option<f64> {
    let peak = h.iter().fold(0f32, |m, v| m.max(v.abs()));
    if !(peak > 0.0) {
        return None;
    }
    let thr = 0.15 * peak;
    let i = h.iter().position(|v| v.abs() >= thr)?;
    if i == 0 {
        return Some(0.0);
    }
    let (a, b) = (h[i - 1].abs(), h[i].abs());
    let frac = if b > a { ((thr - a) / (b - a)).clamp(0.0, 1.0) } else { 1.0 };
    Some((i - 1) as f64 + frac as f64)
}

/// Splits a response into a pure delay and a minimum-phase response with the same
/// magnitude, and returns that response time-reversed (ready for a dot product against
/// a history buffer) starting `pre_roll` samples in, plus the delay in fractional
/// samples (onset minus pre-roll).
///
/// Interpolating between directions then blends responses that all start at the same
/// instant and have no excess phase, so a blend keeps the high-frequency energy of its
/// neighbours instead of comb-filtering it (measured: see `interpolation_keeps_top_octave`),
/// and the interaural time difference is carried entirely by the delays, which the
/// renderer applies as fractional delays. Minimum-phase-plus-delay is the usual
/// approximation for HRTF rendering; it drops the all-pass part of each response, which
/// listening studies have found hard to hear for most directions. Returns NaN as the
/// delay for an all-zero response.
fn align(h: &[f32], taps: usize, pre_roll: usize) -> (Vec<f32>, f32) {
    let Some(on) = onset(h) else { return (vec![0f32; taps], f32::NAN) };
    let m = min_phase(h);
    let mut rev = vec![0f32; taps];
    for k in pre_roll..taps {
        let src = k - pre_roll;
        let mut v = if src < m.len() { m[src] } else { 0.0 };
        // Fade the last few samples so truncation does not ring.
        let from_end = taps - 1 - k;
        if from_end < 8 {
            v *= from_end as f64 / 8.0;
        }
        rev[taps - 1 - k] = v as f32;
    }
    (rev, (on - pre_roll as f64) as f32)
}

/// The minimum-phase response with the same magnitude as `h` (real-cepstrum method).
fn min_phase(h: &[f32]) -> Vec<f64> {
    use super::fft::{fft, Complex};
    let n = (h.len() * 8).next_power_of_two().max(1024);
    let mut a = vec![Complex::default(); n];
    for (i, &v) in h.iter().enumerate() {
        a[i] = Complex::new(v as f64, 0.0);
    }
    fft(&mut a, false);
    let peak = a.iter().fold(0f64, |m, c| m.max(c.norm_sqr().sqrt()));
    let floor = (peak * 1e-5).max(1e-30);
    for c in a.iter_mut() {
        *c = Complex::new(c.norm_sqr().sqrt().max(floor).ln(), 0.0);
    }
    fft(&mut a, true); // real cepstrum
    for i in 1..n / 2 {
        a[i] = Complex::new(2.0 * a[i].re, 0.0);
    }
    for c in a.iter_mut().skip(n / 2 + 1) {
        *c = Complex::default();
    }
    a[0] = Complex::new(a[0].re, 0.0);
    a[n / 2] = Complex::new(a[n / 2].re, 0.0);
    fft(&mut a, false);
    for c in a.iter_mut() {
        let r = c.re.exp();
        *c = Complex::polar(r, c.im);
    }
    fft(&mut a, true);
    a.iter().take(h.len()).map(|c| c.re).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::fft::{fft, Complex};

    fn band_energy(rev: &[f32], sr: f64, lo: f64, hi: f64) -> f64 {
        let n = 1024;
        let mut a = vec![Complex::default(); n];
        for (t, v) in rev.iter().rev().enumerate() {
            a[t] = Complex::new(*v as f64, 0.0);
        }
        fft(&mut a, false);
        let (k0, k1) = ((lo * n as f64 / sr) as usize, (hi * n as f64 / sr) as usize);
        (k0..k1).map(|k| a[k].norm_sqr()).sum()
    }

    /// Average and worst loss (dB) of 8-16 kHz energy when blending each pair of
    /// neighbouring azimuths half and half, against a phase-coherent blend.
    fn midpoint_loss(set: &HrtfSet) -> (f64, f64) {
        let sr = set.sample_rate as f64;
        let (mut sum, mut worst, mut count) = (0.0, 0f64, 0);
        for ring in &set.rings {
            for i in 0..ring.az.len().saturating_sub(1) {
                for (a, b) in [(&ring.l[i], &ring.l[i + 1]), (&ring.r[i], &ring.r[i + 1])] {
                    let mid: Vec<f32> = a.iter().zip(b.iter()).map(|(x, y)| 0.5 * (x + y)).collect();
                    let (ea, eb) = (band_energy(a, sr, 8000.0, 16000.0), band_energy(b, sr, 8000.0, 16000.0));
                    let em = band_energy(&mid, sr, 8000.0, 16000.0);
                    let ideal = 0.25 * (ea.sqrt() + eb.sqrt()).powi(2);
                    let loss = 10.0 * (ideal / em.max(1e-20)).log10();
                    sum += loss;
                    worst = worst.max(loss);
                    count += 1;
                }
            }
        }
        (sum / count as f64, worst)
    }

    // Measured before this change (onset-aligned raw responses, whole-sample onsets):
    // MIT at 48 kHz averaged 0.47 dB (worst 8.6 dB), SADIE H3 2.87 dB (worst 12.9 dB).
    // Minimum-phase responses measure 0.08 dB (worst 1.4) and 0.21 dB (worst 1.9).
    #[test]
    fn interpolation_keeps_top_octave() {
        for sr in [44100u32, 48000, 96000] {
            let set = HrtfSet::load(PACK, sr).unwrap();
            let (avg, worst) = midpoint_loss(&set);
            assert!(avg < 0.3 && worst < 3.0, "MIT at {}: avg {:.2} worst {:.2}", sr, avg, worst);
        }
        if let Ok(bytes) = std::fs::read("../assets/ear-profiles/sadie-h3.hrir") {
            let set = HrtfSet::load(&bytes, 48000).unwrap();
            let (avg, worst) = midpoint_loss(&set);
            assert!(avg < 0.5 && worst < 3.0, "SADIE H3: avg {:.2} worst {:.2}", avg, worst);
        }
    }

    #[test]
    fn min_phase_keeps_magnitude_and_front_loads_energy() {
        // A delayed, smeared pulse: its minimum-phase version starts at once.
        let mut h = vec![0f32; 128];
        for (i, v) in [0.2f32, -0.5, 1.0, -0.3, 0.1].iter().enumerate() {
            h[40 + i] = *v;
        }
        let m = min_phase(&h);
        let spec = |x: &[f64]| {
            let mut a = vec![Complex::default(); 256];
            for (i, &v) in x.iter().enumerate() {
                a[i] = Complex::new(v, 0.0);
            }
            fft(&mut a, false);
            a.iter().map(|c| c.norm_sqr().sqrt()).collect::<Vec<_>>()
        };
        let (sh, sm) = (spec(&h.iter().map(|&v| v as f64).collect::<Vec<_>>()), spec(&m));
        for k in 0..sh.len() {
            assert!((sh[k] - sm[k]).abs() < 1e-3, "bin {}", k);
        }
        let early: f64 = m[..8].iter().map(|v| v * v).sum();
        let total: f64 = m.iter().map(|v| v * v).sum();
        assert!(early / total > 0.95);
    }

    #[test]
    fn onset_is_fractional() {
        // Linear ramp crossing 15% of the peak a quarter of the way between samples 9 and 10.
        let mut h = vec![0f32; 32];
        h[9] = 0.1;
        h[10] = 0.3;
        h[11] = 1.0;
        let o = onset(&h).unwrap();
        assert!((o - 9.25).abs() < 1e-6, "{}", o);
        assert!(onset(&[0.0; 8]).is_none());
    }

    #[test]
    fn resampling_keeps_pitch_both_ways() {
        // A 1 kHz tone must stay 1 kHz after resampling up or down.
        for &(from, to) in &[(44100.0, 48000.0), (48000.0, 44100.0), (48000.0, 96000.0)] {
            let x: Vec<f32> = (0..2048).map(|i| (2.0 * PI * 1000.0 * i as f64 / from).sin() as f32).collect();
            let y = resample(&x, to / from);
            // Interpolated zero crossings in the middle (the edges are tapered).
            let mid = &y[y.len() / 4..3 * y.len() / 4];
            let times: Vec<f64> = (1..mid.len())
                .filter(|&i| (mid[i - 1] < 0.0) != (mid[i] < 0.0))
                .map(|i| (i - 1) as f64 + (mid[i - 1] / (mid[i - 1] - mid[i])) as f64)
                .collect();
            let span = (times[times.len() - 1] - times[0]) / to;
            let freq = (times.len() - 1) as f64 / 2.0 / span;
            assert!((freq - 1000.0).abs() < 1.0, "{} -> {}: {:.2} Hz", from, to, freq);
            // Impulse-response scaling: amplitude goes as 1/ratio, so the filter's gain
            // (the sum of its taps) is unchanged.
            let peak = mid.iter().fold(0f32, |m, v| m.max(v.abs())) as f64;
            assert!((peak - from / to).abs() < 0.05, "{} -> {}: peak {}", from, to, peak);
        }
    }

    #[test]
    fn every_profile_has_the_same_taps_at_a_rate() {
        for sr in [44100u32, 48000, 96000] {
            let set = HrtfSet::load(PACK, sr).unwrap();
            assert_eq!(set.taps, taps_for_rate(sr));
            if let Ok(bytes) = std::fs::read("../assets/ear-profiles/sadie-d1.hrir") {
                assert_eq!(HrtfSet::load(&bytes, sr).unwrap().taps, set.taps);
            }
        }
    }
}

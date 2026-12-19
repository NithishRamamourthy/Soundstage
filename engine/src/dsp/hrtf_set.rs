//! Measured head-related impulse responses and their interpolation.
//!
//! The bundled data is the MIT Media Lab KEMAR dummy-head set (Gardner & Martin, 1994),
//! diffuse-field equalized, packed by the C# engine's `--pack-hrtf`. On load every
//! response is resampled to the engine rate and split into a pure delay (the interaural
//! time difference) and a time-aligned response; the two are interpolated separately,
//! which avoids the comb filtering of blending responses that arrive at different times.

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
        let taps = ((100.0 * ratio).ceil() as usize + 7) / 8 * 8; // keep ~2.3 ms after the onset
        let pre_roll = (6.0 * ratio).round() as usize;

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

/// Windowed-sinc resampling of an impulse response (upsampling only).
fn resample(x: &[f32], ratio: f64) -> Vec<f32> {
    if ratio < 1.0001 {
        return x.to_vec();
    }
    const HALF: i64 = 12;
    let n = (x.len() as f64 * ratio).ceil() as usize;
    let mut y = vec![0f32; n];
    for (m, out) in y.iter_mut().enumerate() {
        let t = m as f64 / ratio;
        let c = t.floor() as i64;
        let mut acc = 0.0;
        for k in (c - HALF + 1)..=(c + HALF) {
            if k < 0 || k >= x.len() as i64 {
                continue;
            }
            let d = t - k as f64;
            let sinc = if d.abs() < 1e-9 { 1.0 } else { (PI * d).sin() / (PI * d) };
            let window = 0.5 + 0.5 * (PI * d / HALF as f64).cos();
            acc += x[k as usize] as f64 * sinc * window;
        }
        *out = (acc / ratio) as f32; // more samples per second, so each carries less
    }
    y
}

/// Removes the leading delay and returns the response time-reversed (ready for a dot
/// product against a history buffer), with the delay removed.
fn align(h: &[f32], taps: usize, pre_roll: usize) -> (Vec<f32>, f32) {
    let peak = h.iter().fold(0f32, |m, v| m.max(v.abs()));
    let onset = h.iter().position(|v| v.abs() >= 0.15 * peak).unwrap_or(0);
    let start = onset.saturating_sub(pre_roll);
    let mut rev = vec![0f32; taps];
    for k in 0..taps {
        let src = start + k;
        let mut v = if src < h.len() { h[src] } else { 0.0 };
        // Fade the last few samples so truncation does not ring.
        let from_end = taps - 1 - k;
        if from_end < 8 {
            v *= from_end as f32 / 8.0;
        }
        rev[taps - 1 - k] = v;
    }
    (rev, start as f32)
}

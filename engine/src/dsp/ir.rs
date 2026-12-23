//! Impulse response import for the room stage: a WAV reader (PCM 16/24/32-bit, float
//! 32/64-bit, mono or stereo, up to 10 s), a windowed-sinc resampler to the engine's rate,
//! normalisation, and a uniformly partitioned FFT convolver (overlap-save) whose `process`
//! is allocation-free.
//!
//! A stereo file convolves left with its first channel and right with its second; a mono
//! file convolves both channels. The convolver works in blocks, so the room stage delays
//! the dry signal by the same block to stay aligned (see `IrEngine::latency`).
//!
//! Another worker is adding a general `PartitionedConvolver` in dsp/convolve.rs; this one
//! is self-contained to avoid depending on unmerged work and may be deduplicated later.

use crate::dsp::fft::{fft, Complex};
use std::f64::consts::PI;
use std::path::Path;

pub const MAX_SECONDS: f64 = 10.0;
pub const MAX_FILE_BYTES: u64 = 80 * 1024 * 1024;
pub const RATE_RANGE: (u32, u32) = (8000, 384000);

/// A decoded impulse response at its file's own rate.
#[derive(Clone, Debug)]
pub struct IrSource {
    pub name: String,
    pub rate: u32,
    pub channels: Vec<Vec<f32>>,
}

impl IrSource {
    pub fn seconds(&self) -> f64 {
        self.channels.first().map(|c| c.len()).unwrap_or(0) as f64 / self.rate.max(1) as f64
    }
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// Decodes a WAV file's bytes into (sample rate, channels).
pub fn parse_wav(bytes: &[u8]) -> Result<(u32, Vec<Vec<f32>>), String> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a WAV file".into());
    }
    let mut fmt: Option<(u16, u16, u32, u16, u16)> = None; // format, channels, rate, align, bits
    let mut data: Option<&[u8]> = None;
    let mut i = 12;
    while i + 8 <= bytes.len() {
        let id = &bytes[i..i + 4];
        let size = u32_at(bytes, i + 4) as usize;
        let start = i + 8;
        // Tolerate a declared size past the end (streamed files): use what is there.
        let end = start.saturating_add(size).min(bytes.len());
        let body = &bytes[start..end];
        if id == b"fmt " {
            if body.len() < 16 {
                return Err("WAV format chunk is too short".into());
            }
            let mut format = u16_at(body, 0);
            if format == 0xFFFE {
                if body.len() < 26 {
                    return Err("WAV extensible format chunk is too short".into());
                }
                format = u16_at(body, 24); // first two bytes of the sub-format GUID
            }
            fmt = Some((
                format,
                u16_at(body, 2),
                u32_at(body, 4),
                u16_at(body, 12),
                u16_at(body, 14),
            ));
        } else if id == b"data" {
            data = Some(body);
        }
        // chunks are word aligned
        i = start.saturating_add(size).saturating_add(size & 1);
    }
    let (format, channels, rate, align, bits) = fmt.ok_or("WAV file has no format chunk")?;
    let data = data.ok_or("WAV file has no audio data")?;
    if channels != 1 && channels != 2 {
        return Err(format!(
            "{} channels; only mono or stereo impulse responses are supported",
            channels
        ));
    }
    if rate < RATE_RANGE.0 || rate > RATE_RANGE.1 {
        return Err(format!("unsupported sample rate {} Hz", rate));
    }
    let bytes_per = match (format, bits) {
        (1, 16) => 2,
        (1, 24) => 3,
        (1, 32) => 4,
        (3, 32) => 4,
        (3, 64) => 8,
        (1, b) | (3, b) => return Err(format!("unsupported {}-bit samples", b)),
        (f, _) => return Err(format!("unsupported WAV encoding (format {})", f)),
    };
    if align as usize != bytes_per * channels as usize {
        return Err("WAV block alignment does not match its format".into());
    }
    let frame_bytes = align as usize;
    let frames = data.len() / frame_bytes;
    if frames == 0 {
        return Err("WAV file has no samples".into());
    }
    if frames as f64 > MAX_SECONDS * rate as f64 {
        return Err(format!("impulse response is longer than {} s", MAX_SECONDS));
    }
    let mut out = vec![Vec::with_capacity(frames); channels as usize];
    for f in 0..frames {
        for (c, ch) in out.iter_mut().enumerate() {
            let o = f * frame_bytes + c * bytes_per;
            let s = &data[o..o + bytes_per];
            let v = match (format, bits) {
                (1, 16) => i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0,
                (1, 24) => ((i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32) / 8_388_608.0,
                (1, 32) => {
                    (i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64 / 2_147_483_648.0) as f32
                }
                (3, 32) => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
                _ => f64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]) as f32,
            };
            if !v.is_finite() {
                return Err("WAV file contains invalid (non-finite) samples".into());
            }
            ch.push(v);
        }
    }
    if out.iter().all(|c| c.iter().all(|v| *v == 0.0)) {
        return Err("impulse response is silent".into());
    }
    Ok((rate, out))
}

/// Reads and decodes an impulse response file after checking the path.
pub fn load_wav_file(path: &str) -> Result<IrSource, String> {
    let p = crate::dsp::fx::check_user_path(path, "wav", true, MAX_FILE_BYTES)?;
    let bytes = std::fs::read(&p).map_err(|e| format!("could not read the file ({})", e))?;
    let (rate, channels) = parse_wav(&bytes)?;
    let name = Path::new(&p)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(IrSource {
        name,
        rate,
        channels,
    })
}

/// Windowed-sinc resampler (Blackman window, 24 zero crossings each side, cutoff at 95%
/// of the lower Nyquist). Offline use only.
pub fn resample(x: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || x.is_empty() {
        return x.to_vec();
    }
    let ratio = to as f64 / from as f64;
    let fc = ratio.min(1.0) * 0.95;
    let half = 24.0 / fc; // input samples each side
    let out_len = ((x.len() as u64 * to as u64).div_ceil(from as u64)) as usize;
    let mut y = vec![0f32; out_len];
    for (n, yv) in y.iter_mut().enumerate() {
        let t = n as f64 / ratio;
        let lo = ((t - half).ceil().max(0.0)) as usize;
        let hi = ((t + half).floor() as isize).min(x.len() as isize - 1);
        let mut acc = 0.0f64;
        let mut k = lo as isize;
        while k <= hi {
            let d = t - k as f64;
            let u = d / half;
            let w = 0.42 + 0.5 * (PI * u).cos() + 0.08 * (2.0 * PI * u).cos();
            let a = fc * d;
            let s = if a.abs() < 1e-12 {
                1.0
            } else {
                (PI * a).sin() / (PI * a)
            };
            acc += x[k as usize] as f64 * fc * s * w;
            k += 1;
        }
        *yv = acc as f32;
    }
    y
}

/// Resamples to `rate`, trims the inaudible tail (below -80 dB of the peak) and scales so
/// the louder channel has unit energy: the wet path then has about the same level as the
/// dry one for broadband sound, whatever the file's own level.
pub fn prepare(src: &IrSource, rate: u32) -> Vec<Vec<f32>> {
    let mut chans: Vec<Vec<f32>> = src
        .channels
        .iter()
        .map(|c| resample(c, src.rate, rate))
        .collect();
    let peak = chans.iter().flatten().fold(0f32, |a, v| a.max(v.abs()));
    let floor = peak * 1e-4;
    let last = chans
        .iter()
        .map(|c| {
            c.iter()
                .rposition(|v| v.abs() > floor)
                .map(|i| i + 1)
                .unwrap_or(0)
        })
        .max()
        .unwrap_or(0)
        .max(1);
    for c in &mut chans {
        c.truncate(last);
    }
    let energy = chans
        .iter()
        .map(|c| c.iter().map(|v| (*v as f64).powi(2)).sum::<f64>())
        .fold(0.0, f64::max);
    if energy > 0.0 {
        let g = (1.0 / energy.sqrt()) as f32;
        for v in chans.iter_mut().flatten() {
            *v *= g;
        }
    }
    chans
}

/// Partition size by length: longer responses use longer blocks to keep the CPU cost
/// bounded, at the price of more delay.
pub fn block_for(len: usize, rate: u32) -> usize {
    let secs = len as f64 / rate.max(1) as f64;
    if secs <= 1.0 {
        256
    } else if secs <= 3.0 {
        512
    } else {
        1024
    }
}

/// Uniformly partitioned overlap-save convolver for two channels. Both channels share one
/// complex FFT each way per block (left in the real part, right in the imaginary part).
pub struct IrEngine {
    block: usize,
    parts: usize,
    stereo_ir: bool,
    h: [Vec<Complex>; 2],
    fdl: [Vec<Complex>; 2],
    head: usize,
    xin: [Vec<f32>; 2],
    pos: usize,
    out: [Vec<f32>; 2],
    dry: [Vec<f32>; 2],
    work: Vec<Complex>,
    acc: [Vec<Complex>; 2],
}

impl IrEngine {
    /// Builds an engine for `rate` from a decoded file (resampled and normalised here).
    pub fn new(src: &IrSource, rate: u32) -> IrEngine {
        let chans = prepare(src, rate);
        let len = chans[0].len();
        let block = block_for(len, rate);
        IrEngine::from_taps(&chans, block)
    }

    /// Builds from taps already at the engine rate (1 or 2 channels).
    pub fn from_taps(chans: &[Vec<f32>], block: usize) -> IrEngine {
        let n = 2 * block;
        let len = chans.iter().map(|c| c.len()).max().unwrap_or(1).max(1);
        let parts = len.div_ceil(block);
        let bins = block + 1;
        let stereo_ir = chans.len() > 1;
        let mut h = [Vec::new(), Vec::new()];
        let mut work = vec![Complex::default(); n];
        for (c, hc) in h.iter_mut().enumerate().take(if stereo_ir { 2 } else { 1 }) {
            hc.resize(parts * bins, Complex::default());
            for p in 0..parts {
                for (i, w) in work.iter_mut().enumerate() {
                    let idx = p * block + i;
                    let v = if i < block {
                        chans[c].get(idx).copied().unwrap_or(0.0)
                    } else {
                        0.0
                    };
                    *w = Complex::new(v as f64, 0.0);
                }
                fft(&mut work, false);
                hc[p * bins..(p + 1) * bins].copy_from_slice(&work[..bins]);
            }
        }
        IrEngine {
            block,
            parts,
            stereo_ir,
            h,
            fdl: [
                vec![Complex::default(); parts * bins],
                vec![Complex::default(); parts * bins],
            ],
            head: 0,
            xin: [vec![0.0; n], vec![0.0; n]],
            pos: 0,
            out: [vec![0.0; block], vec![0.0; block]],
            dry: [vec![0.0; block], vec![0.0; block]],
            work,
            acc: [
                vec![Complex::default(); bins],
                vec![Complex::default(); bins],
            ],
        }
    }

    /// Delay of both outputs (wet and the matching dry), in samples.
    pub fn latency(&self) -> usize {
        self.block
    }

    pub fn reset(&mut self) {
        for v in self.fdl.iter_mut() {
            v.fill(Complex::default());
        }
        for v in self
            .xin
            .iter_mut()
            .chain(self.out.iter_mut())
            .chain(self.dry.iter_mut())
        {
            v.fill(0.0);
        }
        self.pos = 0;
        self.head = 0;
    }

    /// One frame in; the dry and wet frames from `latency()` samples ago out.
    #[inline]
    pub fn process_frame(&mut self, l: f32, r: f32) -> (f32, f32, f32, f32) {
        let p = self.pos;
        let res = (
            self.dry[0][p],
            self.dry[1][p],
            self.out[0][p],
            self.out[1][p],
        );
        self.xin[0][self.block + p] = l;
        self.xin[1][self.block + p] = r;
        self.pos += 1;
        if self.pos == self.block {
            self.run_block();
            self.pos = 0;
        }
        res
    }

    fn run_block(&mut self) {
        let (b, n, bins, parts) = (self.block, 2 * self.block, self.block + 1, self.parts);
        for c in 0..2 {
            self.dry[c].copy_from_slice(&self.xin[c][b..]);
        }
        for i in 0..n {
            self.work[i] = Complex::new(self.xin[0][i] as f64, self.xin[1][i] as f64);
        }
        fft(&mut self.work, false);
        let slot = self.head * bins;
        for k in 0..bins {
            let z = self.work[k];
            let zc = self.work[(n - k) % n];
            let zc = Complex::new(zc.re, -zc.im);
            let s = z + zc;
            let d = z - zc;
            self.fdl[0][slot + k] = Complex::new(0.5 * s.re, 0.5 * s.im);
            // (z - conj) / 2j
            self.fdl[1][slot + k] = Complex::new(0.5 * d.im, -0.5 * d.re);
        }
        for acc in &mut self.acc {
            acc.fill(Complex::default());
        }
        for p in 0..parts {
            let age = (self.head + parts - p) % parts;
            let xs = age * bins;
            let hs = p * bins;
            for c in 0..2 {
                let h = if self.stereo_ir {
                    &self.h[c]
                } else {
                    &self.h[0]
                };
                let (x, a) = (&self.fdl[c][xs..xs + bins], &mut self.acc[c]);
                let hh = &h[hs..hs + bins];
                for k in 0..bins {
                    a[k] += x[k] * hh[k];
                }
            }
        }
        // Y = A0 + j A1 over the full spectrum (each A is Hermitian)
        for k in 0..bins {
            let (a0, a1) = (self.acc[0][k], self.acc[1][k]);
            self.work[k] = Complex::new(a0.re - a1.im, a0.im + a1.re);
            if k > 0 && k < b {
                // conj(a0) + j conj(a1)
                self.work[n - k] = Complex::new(a0.re + a1.im, -a0.im + a1.re);
            }
        }
        fft(&mut self.work, true);
        for i in 0..b {
            self.out[0][i] = self.work[b + i].re as f32;
            self.out[1][i] = self.work[b + i].im as f32;
        }
        for xin in &mut self.xin {
            xin.copy_within(b..n, 0);
        }
        self.head = (self.head + 1) % parts;
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::dsp::Rng;

    /// Builds a WAV file in memory.
    pub fn wav(format: u16, bits: u16, rate: u32, chans: &[Vec<f64>]) -> Vec<u8> {
        let nch = chans.len() as u16;
        let bps = bits as usize / 8;
        let frames = chans[0].len();
        let mut data = Vec::new();
        for f in 0..frames {
            for c in chans {
                let v = c[f];
                match (format, bits) {
                    (1, 16) => {
                        data.extend_from_slice(&((v * 32767.0).round() as i16).to_le_bytes())
                    }
                    (1, 24) => {
                        let i = (v * 8_388_607.0).round() as i32;
                        data.extend_from_slice(&i.to_le_bytes()[..3]);
                    }
                    (1, 32) => data
                        .extend_from_slice(&((v * 2_147_483_647.0).round() as i32).to_le_bytes()),
                    (3, 32) => data.extend_from_slice(&(v as f32).to_le_bytes()),
                    (3, 64) => data.extend_from_slice(&v.to_le_bytes()),
                    _ => panic!(),
                }
            }
        }
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&((36 + data.len()) as u32).to_le_bytes());
        b.extend_from_slice(b"WAVE");
        b.extend_from_slice(b"fmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&format.to_le_bytes());
        b.extend_from_slice(&nch.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * (bps * nch as usize) as u32).to_le_bytes());
        b.extend_from_slice(&((bps * nch as usize) as u16).to_le_bytes());
        b.extend_from_slice(&bits.to_le_bytes());
        // an extra chunk with an odd size, to exercise padding
        b.extend_from_slice(b"LIST");
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&[1, 2, 3, 0]);
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(&data);
        b
    }

    fn decaying(n: usize, seed: u64) -> Vec<f64> {
        let mut rng = Rng::new(seed);
        (0..n)
            .map(|i| rng.signed() * 0.8 * (-(i as f64) / (n as f64 / 5.0)).exp())
            .collect()
    }

    #[test]
    fn parses_every_supported_encoding() {
        let a = decaying(500, 1);
        let b = decaying(500, 2);
        for &(fmt, bits, tol) in &[
            (1u16, 16u16, 1.0 / 16000.0),
            (1, 24, 1e-6),
            (1, 32, 1e-7),
            (3, 32, 1e-7),
            (3, 64, 1e-7),
        ] {
            for chans in [vec![a.clone()], vec![a.clone(), b.clone()]] {
                let bytes = wav(fmt, bits, 44100, &chans);
                let (rate, got) =
                    parse_wav(&bytes).unwrap_or_else(|e| panic!("{} {}: {}", fmt, bits, e));
                assert_eq!(rate, 44100);
                assert_eq!(got.len(), chans.len());
                for (g, w) in got.iter().zip(chans.iter()) {
                    assert_eq!(g.len(), w.len());
                    for (x, y) in g.iter().zip(w.iter()) {
                        assert!(
                            (*x as f64 - y).abs() <= tol,
                            "{} {}: {} vs {}",
                            fmt,
                            bits,
                            x,
                            y
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn parses_extensible_format() {
        let mut bytes = wav(3, 32, 48000, &[decaying(100, 3)]);
        // turn the 16-byte fmt chunk into a 40-byte extensible one
        let fmt_at = 12;
        let mut ext = Vec::new();
        ext.extend_from_slice(b"fmt ");
        ext.extend_from_slice(&40u32.to_le_bytes());
        ext.extend_from_slice(&0xFFFEu16.to_le_bytes());
        ext.extend_from_slice(&bytes[fmt_at + 10..fmt_at + 24]);
        ext.extend_from_slice(&22u16.to_le_bytes()); // cbSize
        ext.extend_from_slice(&32u16.to_le_bytes()); // valid bits
        ext.extend_from_slice(&4u32.to_le_bytes()); // channel mask
        ext.extend_from_slice(&3u16.to_le_bytes()); // GUID starts with the format code
        ext.extend_from_slice(&[0u8; 14]);
        bytes.splice(fmt_at..fmt_at + 24, ext);
        let (rate, got) = parse_wav(&bytes).unwrap();
        assert_eq!((rate, got.len(), got[0].len()), (48000, 1, 100));
    }

    #[test]
    fn rejects_malformed_files() {
        let good = wav(1, 16, 48000, &[decaying(100, 4)]);
        assert!(parse_wav(&good).is_ok());
        assert!(parse_wav(b"").is_err());
        assert!(parse_wav(b"RIFF\0\0\0\0WAVX").is_err());
        assert!(parse_wav(&good[..30]).is_err()); // cut inside the format chunk
                                                  // 8-bit and 5 channels are refused
        assert!(parse_wav(&wav(1, 16, 48000, &vec![decaying(10, 5); 5])).is_err());
        let mut b = good.clone();
        b[34] = 8; // bits per sample
        assert!(parse_wav(&b).is_err());
        let mut b = good.clone();
        b[24..28].copy_from_slice(&1000u32.to_le_bytes()); // rate
        assert!(parse_wav(&b).is_err());
        let mut b = good.clone();
        b[32] = 7; // block align
        assert!(parse_wav(&b).is_err());
        // silent, non-finite, and too long
        assert!(parse_wav(&wav(1, 16, 48000, &[vec![0.0; 100]])).is_err());
        assert!(parse_wav(&wav(3, 32, 48000, &[vec![f64::NAN; 10]])).is_err());
        assert!(parse_wav(&wav(1, 16, 8000, &[vec![0.1; 8000 * 11]])).is_err());
        // no data chunk
        assert!(parse_wav(&good[..36 + 12]).is_err());
    }

    #[test]
    fn resampler_preserves_a_sine() {
        let (from, to) = (44100u32, 48000u32);
        let f = 1000.0;
        let x: Vec<f32> = (0..44100)
            .map(|i| (2.0 * PI * f * i as f64 / from as f64).sin() as f32)
            .collect();
        let y = resample(&x, from, to);
        assert_eq!(y.len(), 48000);
        for (n, v) in y.iter().enumerate().skip(2000).take(40000) {
            let want = (2.0 * PI * f * n as f64 / to as f64).sin();
            assert!((*v as f64 - want).abs() < 2e-3, "{}: {} vs {}", n, v, want);
        }
        // downsampling removes content above the new Nyquist
        let hi: Vec<f32> = (0..96000)
            .map(|i| (2.0 * PI * 30000.0 * i as f64 / 96000.0).sin() as f32)
            .collect();
        let y = resample(&hi, 96000, 48000);
        let rms = (y[2000..46000]
            .iter()
            .map(|v| (*v as f64).powi(2))
            .sum::<f64>()
            / 44000.0)
            .sqrt();
        assert!(rms < 0.01, "{}", rms);
    }

    fn direct(x: &[f32], h: &[f32]) -> Vec<f64> {
        let mut y = vec![0f64; x.len()];
        for n in 0..x.len() {
            let mut acc = 0.0;
            for (k, hv) in h.iter().enumerate() {
                if k > n {
                    break;
                }
                acc += *hv as f64 * x[n - k] as f64;
            }
            y[n] = acc;
        }
        y
    }

    #[test]
    fn convolver_matches_direct_convolution() {
        let mut rng = Rng::new(9);
        let n = 5000;
        let xl: Vec<f32> = (0..n).map(|_| rng.signed() as f32).collect();
        let xr: Vec<f32> = (0..n).map(|_| rng.signed() as f32).collect();
        let hl: Vec<f32> = decaying(700, 11).iter().map(|v| *v as f32).collect();
        let hr: Vec<f32> = decaying(650, 12).iter().map(|v| *v as f32).collect();
        for stereo in [true, false] {
            let taps = if stereo {
                vec![hl.clone(), hr.clone()]
            } else {
                vec![hl.clone()]
            };
            let mut e = IrEngine::from_taps(&taps, 256);
            let lat = e.latency();
            let wl = direct(&xl, &hl);
            let wr = direct(&xr, if stereo { &hr } else { &hl });
            for i in 0..n {
                let (dl, dr, yl, yr) = e.process_frame(xl[i], xr[i]);
                if i >= lat {
                    assert!(
                        (yl as f64 - wl[i - lat]).abs() < 1e-4,
                        "stereo {} L {}: {} vs {}",
                        stereo,
                        i,
                        yl,
                        wl[i - lat]
                    );
                    assert!(
                        (yr as f64 - wr[i - lat]).abs() < 1e-4,
                        "stereo {} R {}",
                        stereo,
                        i
                    );
                    assert_eq!(dl, xl[i - lat]);
                    assert_eq!(dr, xr[i - lat]);
                } else {
                    assert_eq!((dl, dr, yl, yr), (0.0, 0.0, 0.0, 0.0));
                }
            }
        }
    }

    #[test]
    fn prepare_normalises_and_trims() {
        let mut c = decaying(4800, 13);
        c.extend(std::iter::repeat(0.0).take(4800));
        let src = IrSource {
            name: "x".into(),
            rate: 48000,
            channels: vec![c.iter().map(|v| (*v * 0.1) as f32).collect()],
        };
        let p = prepare(&src, 48000);
        assert!(p[0].len() <= 4800);
        let e: f64 = p[0].iter().map(|v| (*v as f64).powi(2)).sum();
        assert!((e - 1.0).abs() < 1e-4);
        // a different rate changes the length accordingly
        let p = prepare(&src, 96000);
        assert!(p[0].len() > 8000 && p[0].len() <= 9700);
    }
}

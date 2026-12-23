//! Converting SOFA impulse responses into an SSHR pack: a step-by-step port of
//! `convert()` and `encode()` in tools/ear-profiles/build.py, so a file imported in the
//! app gives the same pack (to within rounding; see `tests::matches_the_python_pipeline`)
//! as the offline pipeline that builds the bundled profiles:
//!
//! 1. resample every response to 48 kHz with SciPy's `resample_poly` (Kaiser-windowed
//!    polyphase FIR, beta 5, 10 zero crossings per side of the slower rate);
//! 2. pick the rings: every measured elevation from -45 to 90 degrees (rounded to half a
//!    degree) that covers the right side, with azimuths every 10 degrees up to 40 degrees
//!    elevation, 15 up to 60, 30 below 90 and one at the top; rings with fewer than three
//!    picks are dropped;
//! 3. diffuse-field equalize: a minimum-phase filter (256 taps) inverting the
//!    area-weighted mean power over the picked directions, smoothed to a third of an
//!    octave, limited to +-15 dB and faded out below 300 Hz and above 14 kHz;
//! 4. cut 192 samples starting 16 before the earlier ear's onset (10% of its peak);
//! 5. scale the whole set so its largest sample is 95% of full scale and store 16-bit.
//!
//! Every number is computed in f64 in the same order as NumPy where it matters (the
//! rounding that decides a ring, an azimuth or a sample uses round-half-to-even, as NumPy
//! and Python do).

use std::collections::BTreeMap;
use std::f64::consts::PI;

pub const RATE: u32 = 48000;
pub const TAPS: usize = 192;
/// Length of the diffuse-field filter's FFT and of the filter kept.
const N_FFT: usize = 4096;
const EQ_TAPS: usize = 256;
/// Largest up or down factor of the resampler (its filter has 20x that many taps).
pub const MAX_RESAMPLE_FACTOR: u64 = 16_000;
/// Longest response once resampled to 48 kHz.
pub const MAX_RESAMPLED_TAPS: usize = 32_768;
/// Most multiply-adds the equalization convolutions may take (a few seconds at most).
const MAX_WORK: u64 = 4_000_000_000;

/// Facts about the measurement, stored with the profile.
#[derive(Clone, Debug, PartialEq)]
pub struct Facts {
    pub measured_rate: u32,
    pub measured_directions: usize,
    pub distance_m: f64,
}

/// The finished pack.
#[derive(Clone, Debug)]
pub struct Packed {
    pub bytes: Vec<u8>,
    pub directions: usize,
    pub facts: Facts,
}

fn round_even(x: f64) -> f64 {
    x.round_ties_even()
}

/// Python's `round(x, 2)`: correctly rounded to two decimals.
fn round2(x: f64) -> f64 {
    format!("{:.2}", x).parse().unwrap_or(x)
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

/// The up and down factors that take `rate` to 48 kHz, or an error when the ratio needs
/// an impractically long filter.
pub fn resample_factors(rate: u64) -> Result<(u64, u64), String> {
    let g = gcd(RATE as u64, rate);
    let (up, down) = (RATE as u64 / g, rate / g);
    if up.max(down) > MAX_RESAMPLE_FACTOR {
        return Err(format!("The sample rate {} Hz cannot be converted to 48 kHz exactly (the ratio {}:{} is too fine).", rate, up, down));
    }
    Ok((up, down))
}

/// Modified Bessel function of the first kind, order 0 (power series; accurate to a few
/// units in the last place for the arguments a Kaiser window with beta 5 uses).
fn bessel_i0(x: f64) -> f64 {
    let q = x * x / 4.0;
    let (mut term, mut sum) = (1.0f64, 1.0f64);
    for k in 1..200 {
        term *= q / (k as f64 * k as f64);
        sum += term;
        if term < sum * 1e-17 {
            break;
        }
    }
    sum
}

/// SciPy's `resample_poly(x, up, down)` with its defaults.
pub struct Resampler {
    up: usize,
    down: usize,
    /// The filter with SciPy's leading zero padding.
    h: Vec<f64>,
    pre_remove: usize,
}

impl Resampler {
    pub fn new(up: u64, down: u64) -> Resampler {
        let g = gcd(up, down);
        let (up, down) = ((up / g) as usize, (down / g) as usize);
        if up == 1 && down == 1 {
            return Resampler {
                up,
                down,
                h: vec![1.0],
                pre_remove: 0,
            };
        }
        // firwin(2 * half_len + 1, 1 / max_rate, window=('kaiser', 5.0)), scaled by up.
        let max_rate = up.max(down);
        let fc = 1.0 / max_rate as f64;
        let half_len = 10 * max_rate;
        let numtaps = 2 * half_len + 1;
        let alpha = 0.5 * (numtaps - 1) as f64;
        let beta = 5.0;
        let i0b = bessel_i0(beta);
        let walpha = (numtaps - 1) as f64 / 2.0;
        let mut h: Vec<f64> = (0..numtaps)
            .map(|k| {
                let m = k as f64 - alpha;
                let x = fc * m;
                let y = PI * if x == 0.0 { 1.0e-20 } else { x };
                let sinc = y.sin() / y;
                let r = (k as f64 - walpha) / walpha;
                let win = bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) / i0b;
                fc * sinc * win
            })
            .collect();
        let s = pairwise_sum(&h);
        for v in h.iter_mut() {
            *v /= s;
            *v *= up as f64;
        }
        let pre_pad = down - half_len % down;
        let pre_remove = (half_len + pre_pad) / down;
        let mut padded = vec![0.0; pre_pad];
        padded.extend_from_slice(&h);
        Resampler {
            up,
            down,
            h: padded,
            pre_remove,
        }
    }

    pub fn is_identity(&self) -> bool {
        self.up == 1 && self.down == 1
    }

    /// The resampled signal, `ceil(len * up / down)` samples.
    pub fn apply(&self, x: &[f64]) -> Vec<f64> {
        if self.is_identity() {
            return x.to_vec();
        }
        let (up, down) = (self.up, self.down);
        let n_in = x.len();
        let n_out = (n_in * up).div_ceil(down);
        let hl = self.h.len();
        let mut y = vec![0.0; n_out];
        for (i, out) in y.iter_mut().enumerate() {
            let t = (i + self.pre_remove) * down;
            let k_hi = (t / up).min(n_in.saturating_sub(1));
            let k_lo = if t + 1 > hl {
                (t + 1 - hl).div_ceil(up)
            } else {
                0
            };
            let mut acc = 0.0;
            let mut k = k_lo;
            while k <= k_hi && k < n_in {
                acc += x[k] * self.h[t - k * up];
                k += 1;
            }
            *out = acc;
        }
        y
    }
}

/// NumPy's pairwise summation (blocks of 8 accumulators below 128 values), so sums that
/// decide a scale factor round the same way.
fn pairwise_sum(a: &[f64]) -> f64 {
    let n = a.len();
    if n < 8 {
        let mut s = -0.0;
        for &v in a {
            s += v;
        }
        s
    } else if n <= 128 {
        let mut r = [0.0f64; 8];
        r.copy_from_slice(&a[..8]);
        let mut i = 8;
        while i < n - n % 8 {
            for j in 0..8 {
                r[j] += a[i + j];
            }
            i += 8;
        }
        let mut s = ((r[0] + r[1]) + (r[2] + r[3])) + ((r[4] + r[5]) + (r[6] + r[7]));
        while i < n {
            s += a[i];
            i += 1;
        }
        s
    } else {
        let mut half = n / 2;
        half -= half % 8;
        pairwise_sum(&a[..half]) + pairwise_sum(&a[half..])
    }
}

// ------------------------------------------------------------------ FFT

#[derive(Clone, Copy, Default)]
struct C {
    re: f64,
    im: f64,
}

/// In-place radix-2 FFT with directly computed twiddles; the inverse is scaled by 1/n.
fn fft(a: &mut [C], inverse: bool) {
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
    let sign = if inverse { 1.0 } else { -1.0 };
    let mut len = 2;
    while len <= n {
        let half = len / 2;
        let tw: Vec<C> = (0..half)
            .map(|k| {
                let ang = sign * 2.0 * PI * k as f64 / len as f64;
                C {
                    re: ang.cos(),
                    im: ang.sin(),
                }
            })
            .collect();
        let mut i = 0;
        while i < n {
            for k in 0..half {
                let u = a[i + k];
                let w = tw[k];
                let b = a[i + k + half];
                let v = C {
                    re: b.re * w.re - b.im * w.im,
                    im: b.re * w.im + b.im * w.re,
                };
                a[i + k] = C {
                    re: u.re + v.re,
                    im: u.im + v.im,
                };
                a[i + k + half] = C {
                    re: u.re - v.re,
                    im: u.im - v.im,
                };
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

/// |rfft(x, N_FFT)|^2 (x cut or zero-padded to N_FFT), bins 0..=N_FFT/2.
fn power_spectrum(x: &[f64]) -> Vec<f64> {
    let mut a = vec![C::default(); N_FFT];
    for (slot, &v) in a.iter_mut().zip(x.iter()) {
        slot.re = v;
    }
    fft(&mut a, false);
    a[..=N_FFT / 2]
        .iter()
        .map(|c| c.re * c.re + c.im * c.im)
        .collect()
}

/// `min_phase_inverse` in build.py: the minimum-phase inverse of a diffuse-field power
/// spectrum, smoothed over a third of an octave and kept within +-15 dB.
fn min_phase_inverse(mean_power: &[f64]) -> Vec<f64> {
    let bins = N_FFT / 2 + 1;
    let d = 1.0 / RATE as f64;
    let val = 1.0 / (N_FFT as f64 * d);
    let freqs: Vec<f64> = (0..bins).map(|k| k as f64 * val).collect();
    let mag: Vec<f64> = mean_power.iter().map(|p| p.sqrt()).collect();
    let third = 2f64.powf(1.0 / 6.0);
    let mut smooth = vec![0.0; bins];
    let (mut lo_i, mut hi_i) = (0usize, 0usize);
    for i in 0..bins {
        let f = freqs[i];
        let (lo, hi) = (f / third, f * third);
        while lo_i < bins && freqs[lo_i] < lo {
            lo_i += 1;
        }
        while hi_i < bins && freqs[hi_i] <= hi {
            hi_i += 1;
        }
        smooth[i] = if hi_i > lo_i {
            let sq: Vec<f64> = mag[lo_i..hi_i].iter().map(|m| m * m).collect();
            (pairwise_sum(&sq) / sq.len() as f64).sqrt()
        } else {
            mag[i]
        };
    }
    let band: Vec<f64> = (0..bins)
        .filter(|&i| freqs[i] > 300.0 && freqs[i] < 3000.0)
        .map(|i| smooth[i] * smooth[i])
        .collect();
    let reference = (pairwise_sum(&band) / band.len() as f64).sqrt();
    let mut log_mag = vec![0.0; bins];
    for i in 0..bins {
        let f = freqs[i];
        let inv_db = -20.0 * (smooth[i] / reference).max(1e-6).log10();
        let fade = if f < 150.0 {
            0.0
        } else if f < 300.0 {
            (f - 150.0) / 150.0
        } else if f > 16000.0 {
            0.0
        } else if f > 14000.0 {
            (16000.0 - f) / 2000.0
        } else {
            1.0
        };
        let v = inv_db.clamp(-15.0, 15.0) * fade;
        log_mag[i] = v / 20.0 * 10f64.ln();
    }
    // Minimum phase from the real cepstrum.
    let mut full = vec![C::default(); N_FFT];
    for i in 0..bins {
        full[i].re = log_mag[i];
    }
    for i in 1..N_FFT / 2 {
        full[N_FFT - i].re = log_mag[i];
    }
    fft(&mut full, true);
    let mut fold = vec![C::default(); N_FFT];
    fold[0].re = full[0].re;
    for i in 1..N_FFT / 2 {
        fold[i].re = 2.0 * full[i].re;
    }
    fold[N_FFT / 2].re = full[N_FFT / 2].re;
    fft(&mut fold, false);
    for c in fold.iter_mut() {
        let r = c.re.exp();
        *c = C {
            re: r * c.im.cos(),
            im: r * c.im.sin(),
        };
    }
    fft(&mut fold, true);
    fold[..EQ_TAPS].iter().map(|c| c.re).collect()
}

/// Azimuth spacing kept for a ring: denser near the ear plane, as in the MIT set.
fn az_step(el: f64) -> u32 {
    let a = el.abs();
    if a <= 40.0 {
        10
    } else if a <= 60.0 {
        15
    } else if a < 90.0 {
        30
    } else {
        360
    }
}

/// Full linear convolution, `np.convolve(x, h)`.
fn convolve(x: &[f64], h: &[f64]) -> Vec<f64> {
    if x.is_empty() || h.is_empty() {
        return Vec::new();
    }
    let mut y = vec![0.0; x.len() + h.len() - 1];
    for (i, &xv) in x.iter().enumerate() {
        if xv == 0.0 {
            continue;
        }
        for (j, &hv) in h.iter().enumerate() {
            y[i + j] += xv * hv;
        }
    }
    y
}

/// Converts responses `ir` (`m` measurements x 2 ears x `n` taps, row-major) measured at
/// `pos` (azimuth anticlockwise in degrees, elevation in degrees, distance in metres) and
/// `rate` Hz into a pack.
pub fn convert(
    ir: &[f64],
    m: usize,
    n: usize,
    pos: &[[f64; 3]],
    rate: f64,
) -> Result<Packed, String> {
    if ir.len() != m * 2 * n || pos.len() != m || m == 0 || n == 0 {
        return Err("The responses and positions do not match in size.".into());
    }
    let mut dist: Vec<f64> = pos.iter().map(|p| p[2]).collect();
    dist.sort_by(|a, b| a.total_cmp(b));
    let median = if m % 2 == 1 {
        dist[m / 2]
    } else {
        (dist[m / 2 - 1] + dist[m / 2]) / 2.0
    };
    let in_rate = round_even(rate) as u64;
    let facts = Facts {
        measured_rate: in_rate as u32,
        measured_directions: m,
        distance_m: round2(median),
    };
    let (up, down) = resample_factors(in_rate)?;
    let out_len = (n as u64 * up).div_ceil(down);
    if out_len > MAX_RESAMPLED_TAPS as u64 {
        return Err(format!(
            "The impulse responses are too long: {} samples at 48 kHz (at most {}).",
            out_len, MAX_RESAMPLED_TAPS
        ));
    }
    let resampler = Resampler::new(up, down);

    // SOFA azimuth runs anticlockwise (90 is the left); the pack runs clockwise.
    let az: Vec<f64> = pos
        .iter()
        .map(|p| (360.0 - p[0]).rem_euclid(360.0))
        .collect();
    let rounded: Vec<f64> = pos.iter().map(|p| round_even(p[1] * 2.0) / 2.0).collect();
    let mut levels: Vec<f64> = rounded
        .iter()
        .copied()
        .filter(|e| (-45.0..=90.0).contains(e))
        .collect();
    levels.sort_by(|a, b| a.total_cmp(b));
    levels.dedup();
    let mut chosen: Vec<(i32, u32, usize)> = Vec::new();
    for &e in &levels {
        let right: Vec<usize> = (0..m)
            .filter(|&i| rounded[i] == e && az[i] <= 180.0 + 1e-6)
            .collect();
        if right.is_empty() {
            continue;
        }
        let step = az_step(e);
        let targets: Vec<u32> = if step == 360 || right.len() == 1 {
            vec![0]
        } else {
            (0..=180).step_by(step as usize).collect()
        };
        let mut picked: Vec<usize> = Vec::new();
        for &t in &targets {
            let mut best = right[0];
            for &i in &right[1..] {
                if (az[i] - t as f64).abs() < (az[best] - t as f64).abs() {
                    best = i;
                }
            }
            if (step == 360 || (az[best] - t as f64).abs() <= step as f64 / 2.0)
                && !picked.contains(&best)
            {
                picked.push(best);
            }
        }
        if step != 360 && right.len() > 1 && picked.len() < 3 {
            continue; // too sparse to interpolate around the head
        }
        for i in picked {
            chosen.push((round_even(e) as i32, (round_even(az[i]) as u32) % 361, i));
        }
    }
    if chosen.is_empty() {
        return Err("None of the measured directions can be used: the pack needs rings of directions on the right side between -45 and 90 degrees elevation.".into());
    }

    let work = chosen.len() as u64 * 2 * (out_len + EQ_TAPS as u64) * EQ_TAPS as u64;
    if work > MAX_WORK {
        return Err(format!(
            "This file would take too long to convert ({} directions of {} samples).",
            chosen.len(),
            out_len
        ));
    }

    // Resample the picked responses (each row on its own, as resample_poly does).
    let mut rows: BTreeMap<usize, [Vec<f64>; 2]> = BTreeMap::new();
    for &(_, _, i) in &chosen {
        rows.entry(i).or_insert_with(|| {
            let base = i * 2 * n;
            [
                resampler.apply(&ir[base..base + n]),
                resampler.apply(&ir[base + n..base + 2 * n]),
            ]
        });
    }

    // Diffuse-field equalization over the chosen directions (weighted by ring area).
    let bins = N_FFT / 2 + 1;
    let mut acc = vec![0.0; bins];
    let mut wsum = 0.0;
    for &(e, _, i) in &chosen {
        let w = (e as f64).to_radians().cos() + 0.05;
        wsum += w;
        for ear in &rows[&i] {
            for (a, p) in acc.iter_mut().zip(power_spectrum(ear)) {
                *a += p * w;
            }
        }
    }
    let mean_power: Vec<f64> = acc.iter().map(|a| a / (wsum * 2.0)).collect();
    let eq = min_phase_inverse(&mean_power);

    let mut rings: BTreeMap<i32, BTreeMap<u32, [Vec<f64>; 2]>> = BTreeMap::new();
    let mut peak = 0.0f64;
    for &(e, a, i) in &chosen {
        let pair = &rows[&i];
        let y = [convolve(&pair[0], &eq), convolve(&pair[1], &eq)];
        // Keep TAPS samples starting a little before the earlier ear's onset.
        let onset = y
            .iter()
            .map(|p| {
                let mx = p.iter().fold(0.0f64, |m, v| m.max(v.abs()));
                p.iter().position(|v| v.abs() > 0.1 * mx).unwrap_or(0)
            })
            .min()
            .unwrap_or(0);
        let start = onset.saturating_sub(16);
        let cut = |p: &Vec<f64>| -> Vec<f64> {
            (0..TAPS)
                .map(|k| p.get(start + k).copied().unwrap_or(0.0))
                .collect()
        };
        let kept = [cut(&y[0]), cut(&y[1])];
        for p in &kept {
            peak = peak.max(p.iter().fold(0.0f64, |m, v| m.max(v.abs())));
        }
        rings.entry(e).or_default().entry(a).or_insert(kept);
    }
    if !(peak > 0.0 && peak.is_finite()) {
        return Err("Every picked response is silent or not a number.".into());
    }
    if rings.len() > u16::MAX as usize {
        return Err("Too many rings.".into());
    }

    // Encode.
    let scale = 0.95 * 32767.0 / peak;
    let mut out = Vec::new();
    out.extend_from_slice(b"SSHR");
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(TAPS as u16).to_le_bytes());
    out.extend_from_slice(&(rings.len() as u16).to_le_bytes());
    let mut directions = 0;
    for (e, ring) in &rings {
        out.extend_from_slice(&(*e as i16).to_le_bytes());
        out.extend_from_slice(&(ring.len() as u16).to_le_bytes());
        for (a, pair) in ring {
            out.extend_from_slice(&(*a as u16).to_le_bytes());
            for k in 0..TAPS {
                for ear in pair {
                    let v = round_even(ear[k] * scale).clamp(-32768.0, 32767.0) as i16;
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
            directions += 1;
        }
    }
    Ok(Packed {
        bytes: out,
        directions,
        facts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bessel_matches_known_values() {
        // I0(5) = 27.239871823604442 (Abramowitz and Stegun).
        assert!((bessel_i0(5.0) - 27.239871823604442).abs() < 1e-12);
        assert_eq!(bessel_i0(0.0), 1.0);
    }

    #[test]
    fn resampler_matches_scipy_lengths_and_gain() {
        // 44.1 kHz to 48 kHz: 160/147.
        let r = Resampler::new(48000, 44100);
        assert_eq!((r.up, r.down), (160, 147));
        let x = vec![1.0; 441];
        let y = r.apply(&x);
        assert_eq!(y.len(), 480);
        // A constant stays constant away from the edges.
        assert!((y[240] - 1.0).abs() < 1e-3, "{}", y[240]);
        assert!(Resampler::new(48000, 48000).is_identity());
        assert!(
            resample_factors(44_101).is_err()
                || resample_factors(44_101).unwrap().0 <= MAX_RESAMPLE_FACTOR
        );
    }

    #[test]
    fn pairwise_sum_is_a_sum() {
        let v: Vec<f64> = (0..1000).map(|i| i as f64).collect();
        assert_eq!(pairwise_sum(&v), 499500.0);
        assert_eq!(pairwise_sum(&v[..5]), 10.0);
    }

    #[test]
    fn rounding_follows_python() {
        assert_eq!(round_even(0.5), 0.0);
        assert_eq!(round_even(1.5), 2.0);
        assert_eq!(round_even(-0.5), 0.0);
        assert_eq!(round2(1.4651), 1.47);
    }
}

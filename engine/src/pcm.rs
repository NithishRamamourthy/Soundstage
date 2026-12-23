//! Sample formats Windows devices use, and conversion to and from the engine's 32-bit
//! float. All little-endian, as on every Windows PC.
//!
//! WAVEFORMATEXTENSIBLE stores a sample with fewer valid bits than its container
//! (24 bits in 32, say) left-justified: the valid bits are the most significant ones and
//! the rest are zero. Reading it as a full 32-bit sample is therefore exact; writing it
//! keeps only the valid bits.

/// One sample's encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleFormat {
    /// 32-bit IEEE float, -1.0 to 1.0.
    F32,
    /// 16-bit signed integer.
    I16,
    /// 24-bit signed integer packed in three bytes.
    I24,
    /// 24 valid bits, left-justified in a 32-bit container.
    I24In32,
    /// 32-bit signed integer.
    I32,
}

impl SampleFormat {
    /// The format for a container size, valid bit count and float flag; None for
    /// encodings the engine does not handle (8-bit, 64-bit float, 20-bit and so on).
    pub fn from_wave(bits: u16, valid_bits: u16, is_float: bool) -> Option<SampleFormat> {
        let valid = if valid_bits == 0 { bits } else { valid_bits };
        if is_float {
            return if bits == 32 && valid == 32 {
                Some(SampleFormat::F32)
            } else {
                None
            };
        }
        match (bits, valid) {
            (16, 16) => Some(SampleFormat::I16),
            (24, 24) => Some(SampleFormat::I24),
            (32, 24) => Some(SampleFormat::I24In32),
            (32, 32) => Some(SampleFormat::I32),
            _ => None,
        }
    }

    /// Bytes per sample (the container size).
    pub fn bytes(self) -> usize {
        match self {
            SampleFormat::I16 => 2,
            SampleFormat::I24 => 3,
            SampleFormat::F32 | SampleFormat::I24In32 | SampleFormat::I32 => 4,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            SampleFormat::F32 => "32-bit float",
            SampleFormat::I16 => "16-bit PCM",
            SampleFormat::I24 => "24-bit PCM",
            SampleFormat::I24In32 => "24-bit PCM in 32",
            SampleFormat::I32 => "32-bit PCM",
        }
    }
}

const I16_SCALE: f32 = 32768.0;
const I24_SCALE: f32 = 8_388_608.0;
const I32_SCALE: f64 = 2_147_483_648.0;

/// Reads `dst.len()` samples (or as many as `src` holds) into float. Returns the number
/// of samples converted.
pub fn decode(fmt: SampleFormat, src: &[u8], dst: &mut [f32]) -> usize {
    let n = dst.len().min(src.len() / fmt.bytes());
    match fmt {
        SampleFormat::F32 => {
            for (d, b) in dst[..n].iter_mut().zip(src.chunks_exact(4)) {
                *d = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            }
        }
        SampleFormat::I16 => {
            for (d, b) in dst[..n].iter_mut().zip(src.chunks_exact(2)) {
                *d = i16::from_le_bytes([b[0], b[1]]) as f32 / I16_SCALE;
            }
        }
        SampleFormat::I24 => {
            for (d, b) in dst[..n].iter_mut().zip(src.chunks_exact(3)) {
                // Put the three bytes in the top of an i32 and shift back down to extend
                // the sign.
                let v = i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8;
                *d = v as f32 / I24_SCALE;
            }
        }
        SampleFormat::I24In32 | SampleFormat::I32 => {
            for (d, b) in dst[..n].iter_mut().zip(src.chunks_exact(4)) {
                *d = (i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64 / I32_SCALE) as f32;
            }
        }
    }
    n
}

/// Limits a sample to full scale; true if it had to be changed (over full scale or not
/// a number).
#[inline]
pub fn clamp_sample(v: f32) -> (f32, bool) {
    if v.is_nan() {
        (0.0, true)
    } else if v > 1.0 {
        (1.0, true)
    } else if v < -1.0 {
        (-1.0, true)
    } else {
        (v, false)
    }
}

/// Writes `src` into `dst` in the device's format, never past full scale. Returns
/// (samples written, samples that had to be clipped).
pub fn encode(fmt: SampleFormat, src: &[f32], dst: &mut [u8]) -> (usize, usize) {
    let n = src.len().min(dst.len() / fmt.bytes());
    let mut clipped = 0usize;
    let mut next = |v: f32| -> f32 {
        let (c, hit) = clamp_sample(v);
        clipped += hit as usize;
        c
    };
    match fmt {
        SampleFormat::F32 => {
            for (b, &v) in dst.chunks_exact_mut(4).zip(&src[..n]) {
                b.copy_from_slice(&next(v).to_le_bytes());
            }
        }
        SampleFormat::I16 => {
            for (b, &v) in dst.chunks_exact_mut(2).zip(&src[..n]) {
                let s = (next(v) * I16_SCALE).round().clamp(-32768.0, 32767.0) as i16;
                b.copy_from_slice(&s.to_le_bytes());
            }
        }
        SampleFormat::I24 => {
            for (b, &v) in dst.chunks_exact_mut(3).zip(&src[..n]) {
                let s = (next(v) * I24_SCALE)
                    .round()
                    .clamp(-8_388_608.0, 8_388_607.0) as i32;
                let x = s.to_le_bytes();
                b.copy_from_slice(&x[..3]);
            }
        }
        SampleFormat::I24In32 => {
            for (b, &v) in dst.chunks_exact_mut(4).zip(&src[..n]) {
                let s = (next(v) * I24_SCALE)
                    .round()
                    .clamp(-8_388_608.0, 8_388_607.0) as i32;
                b.copy_from_slice(&(s << 8).to_le_bytes());
            }
        }
        SampleFormat::I32 => {
            for (b, &v) in dst.chunks_exact_mut(4).zip(&src[..n]) {
                let s = (next(v) as f64 * I32_SCALE)
                    .round()
                    .clamp(-2_147_483_648.0, 2_147_483_647.0) as i32;
                b.copy_from_slice(&s.to_le_bytes());
            }
        }
    }
    (n, clipped)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [SampleFormat; 5] = [
        SampleFormat::F32,
        SampleFormat::I16,
        SampleFormat::I24,
        SampleFormat::I24In32,
        SampleFormat::I32,
    ];

    #[test]
    fn recognises_formats() {
        assert_eq!(
            SampleFormat::from_wave(32, 32, true),
            Some(SampleFormat::F32)
        );
        assert_eq!(
            SampleFormat::from_wave(32, 0, true),
            Some(SampleFormat::F32)
        );
        assert_eq!(
            SampleFormat::from_wave(16, 16, false),
            Some(SampleFormat::I16)
        );
        assert_eq!(
            SampleFormat::from_wave(24, 24, false),
            Some(SampleFormat::I24)
        );
        assert_eq!(
            SampleFormat::from_wave(32, 24, false),
            Some(SampleFormat::I24In32)
        );
        assert_eq!(
            SampleFormat::from_wave(32, 32, false),
            Some(SampleFormat::I32)
        );
        assert_eq!(SampleFormat::from_wave(8, 8, false), None);
        assert_eq!(SampleFormat::from_wave(64, 64, true), None);
        assert_eq!(SampleFormat::from_wave(24, 20, false), None);
    }

    #[test]
    fn known_integer_values_decode_exactly() {
        let mut out = [0f32; 3];
        decode(
            SampleFormat::I16,
            &[0x00, 0x80, 0xFF, 0x7F, 0x00, 0x40],
            &mut out,
        );
        assert_eq!(out, [-1.0, 32767.0 / 32768.0, 0.5]);
        decode(
            SampleFormat::I24,
            &[0x00, 0x00, 0x80, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x40],
            &mut out,
        );
        assert_eq!(out, [-1.0, -1.0 / 8_388_608.0, 0.5]);
        // 24-in-32: valid bits at the top, low byte zero.
        decode(
            SampleFormat::I24In32,
            &[
                0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x40, 0x00, 0x00, 0x00, 0x00,
            ],
            &mut out,
        );
        assert_eq!(out, [-0.5, 0.5, 0.0]);
        decode(
            SampleFormat::I32,
            &[
                0x00, 0x00, 0x00, 0x80, 0xFF, 0xFF, 0xFF, 0x7F, 0x00, 0x00, 0x00, 0x20,
            ],
            &mut out,
        );
        assert_eq!(out[0], -1.0);
        assert!((out[1] - 1.0).abs() < 1e-6);
        assert_eq!(out[2], 0.25);
    }

    #[test]
    fn round_trips_within_one_step() {
        let src: Vec<f32> = (0..2001).map(|i| -1.0 + i as f32 / 1000.0).collect();
        for fmt in ALL {
            let mut bytes = vec![0u8; src.len() * fmt.bytes()];
            let (n, clipped) = encode(fmt, &src, &mut bytes);
            assert_eq!((n, clipped), (src.len(), 0), "{:?}", fmt);
            let mut back = vec![0f32; src.len()];
            assert_eq!(decode(fmt, &bytes, &mut back), src.len());
            let step = match fmt {
                SampleFormat::I16 => 1.0 / 32768.0,
                SampleFormat::I24 | SampleFormat::I24In32 => 1.0 / 8_388_608.0,
                _ => 1e-7,
            };
            for (a, b) in src.iter().zip(&back) {
                assert!((a - b).abs() <= step, "{:?}: {} became {}", fmt, a, b);
            }
        }
    }

    #[test]
    fn never_writes_past_full_scale_and_counts_clips() {
        let src = [1.5f32, -2.0, 0.25, f32::NAN, 1.0, -1.0];
        for fmt in ALL {
            let mut bytes = vec![0u8; src.len() * fmt.bytes()];
            let (_, clipped) = encode(fmt, &src, &mut bytes);
            assert_eq!(clipped, 3, "{:?}", fmt);
            let mut back = [0f32; 6];
            decode(fmt, &bytes, &mut back);
            assert!(back.iter().all(|v| v.abs() <= 1.0), "{:?}: {:?}", fmt, back);
            assert!(back[0] > 0.999 && back[1] == -1.0 && back[3] == 0.0);
        }
    }

    #[test]
    fn stops_at_the_shorter_buffer() {
        let mut out = [7f32; 4];
        assert_eq!(decode(SampleFormat::I16, &[0, 0, 0, 0, 0], &mut out), 2);
        assert_eq!(out[2], 7.0);
        let mut bytes = [0u8; 7];
        assert_eq!(encode(SampleFormat::F32, &[0.1, 0.2, 0.3], &mut bytes).0, 1);
    }
}

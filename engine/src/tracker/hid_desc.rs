//! HID report value decoding: unit exponents, logical-to-physical scaling and signed
//! bitfields packed in a value array. No Windows, so it is tested on any machine.
//!
//! Ported from sony-head-tracker by Nicholas Slattery and contributors (MIT License,
//! see NOTICE.md).

/// What the descriptor says about one value field.
#[derive(Clone, Copy, Debug, Default)]
pub struct Field {
    pub report_count: u16,
    pub bit_size: u16,
    pub logical_min: i32,
    pub logical_max: i32,
    pub physical_min: i32,
    pub physical_max: i32,
    pub unit_exponent: i8,
}

pub fn descriptor_scale(raw: i64, lmin: i32, lmax: i32, pmin: i32, pmax: i32, exponent: i8) -> f64 {
    if lmax == lmin || (pmax == 0 && pmin == 0) {
        return raw as f64;
    }
    let fraction = (raw as f64 - lmin as f64) / (lmax as f64 - lmin as f64);
    (pmin as f64 + fraction * (pmax as f64 - pmin as f64)) * 10f64.powi(exponent as i32)
}

/// HID unit exponents are a nibble, decoded to -8..=7.
pub fn decode_unit_exponent(exponent: u32) -> i8 {
    let nibble = (exponent & 0x0f) as i8;
    if nibble >= 8 {
        nibble - 16
    } else {
        nibble
    }
}

/// Decodes `report_count` values of `bit_size` bits each from a little-endian packed array.
pub fn decode_packed(out: &mut Vec<f64>, packed: &[u8], field: &Field) {
    out.clear();
    let bits = field.bit_size as usize;
    if bits == 0 || bits > 63 {
        return;
    }
    let mask = (1u64 << bits) - 1;
    for index in 0..field.report_count as usize {
        let offset = index * bits;
        let shift = offset % 8;
        let byte = offset / 8;
        let mut chunk = [0u8; 8];
        if byte < packed.len() {
            let n = (packed.len() - byte).min(8);
            chunk[..n].copy_from_slice(&packed[byte..byte + n]);
        }
        let mut raw = u64::from_le_bytes(chunk) >> shift;
        if shift != 0 && byte + 8 < packed.len() {
            raw |= (packed[byte + 8] as u64) << (64 - shift);
        }
        raw &= mask;
        let mut value = raw as i64;
        if field.logical_min < 0 {
            let sign = 1u64 << (bits - 1);
            value = ((raw ^ sign).wrapping_sub(sign)) as i64;
        }
        out.push(descriptor_scale(
            value,
            field.logical_min,
            field.logical_max,
            field.physical_min,
            field.physical_max,
            field.unit_exponent,
        ));
    }
}

/// Sign-extends a raw value of `bits` bits when the field's logical range is signed.
pub fn sign_extend(raw: u32, bits: u16, logical_min: i32) -> i64 {
    if logical_min < 0 && bits > 0 && bits < 64 {
        let sign = 1u64 << (bits - 1);
        let mask = (1u64 << bits) - 1;
        ((((raw as u64) & mask) ^ sign).wrapping_sub(sign)) as i64
    } else {
        raw as i64
    }
}

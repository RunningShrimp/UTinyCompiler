use super::*;

pub fn eval_float_to_int_c11(
    value: f64,
    to_width: u8,
    to_signed: bool,
) -> Result<u64, FloatToIntFault> {
    if !value.is_finite() {
        return Err(FloatToIntFault::OutOfRangeOrNan);
    }
    let truncated = value.trunc();
    if to_signed {
        let (min_f, max_excl_f) = match to_width {
            8 => (-128.0_f64, 128.0_f64),
            16 => (-32768.0_f64, 32768.0_f64),
            32 => (-2147483648.0_f64, 2147483648.0_f64),
            64 => (-9223372036854775808.0_f64, 9223372036854775808.0_f64),
            _ => unreachable!("valid int width"),
        };
        if truncated < min_f || truncated >= max_excl_f {
            return Err(FloatToIntFault::OutOfRangeOrNan);
        }
        let val = truncated as i64;
        Ok(truncate_bits(val as u64, to_width))
    } else {
        let max_excl_f = match to_width {
            8 => 256.0_f64,
            16 => 65536.0_f64,
            32 => 4294967296.0_f64,
            64 => 18446744073709551616.0_f64,
            _ => unreachable!("valid int width"),
        };
        if truncated < 0.0 || truncated >= max_excl_f {
            return Err(FloatToIntFault::OutOfRangeOrNan);
        }
        let val = truncated as u64;
        Ok(truncate_bits(val, to_width))
    }
}

pub fn eval_float_to_int_go(value: f64, to_width: u8, to_signed: bool) -> u64 {
    if value.is_nan() {
        return 0;
    }
    if to_signed {
        let min_i = match to_width {
            8 => i64::from(i8::MIN),
            16 => i64::from(i16::MIN),
            32 => i64::from(i32::MIN),
            64 => i64::MIN,
            _ => unreachable!("valid int width"),
        };
        let max_i = match to_width {
            8 => i64::from(i8::MAX),
            16 => i64::from(i16::MAX),
            32 => i64::from(i32::MAX),
            64 => i64::MAX,
            _ => unreachable!("valid int width"),
        };
        let (min_f, max_excl_f) = match to_width {
            8 => (-128.0_f64, 128.0_f64),
            16 => (-32768.0_f64, 32768.0_f64),
            32 => (-2147483648.0_f64, 2147483648.0_f64),
            64 => (-9223372036854775808.0_f64, 9223372036854775808.0_f64),
            _ => unreachable!("valid int width"),
        };
        let truncated = value.trunc();
        let clamped = if truncated <= min_f {
            min_i
        } else if truncated >= max_excl_f {
            max_i
        } else {
            truncated as i64
        };
        truncate_bits(clamped as u64, to_width)
    } else {
        let max_u = mask_for_bits(to_width);
        let max_excl_f = match to_width {
            8 => 256.0_f64,
            16 => 65536.0_f64,
            32 => 4294967296.0_f64,
            64 => 18446744073709551616.0_f64,
            _ => unreachable!("valid int width"),
        };
        let truncated = value.trunc();
        if truncated <= 0.0 {
            0
        } else if truncated >= max_excl_f {
            max_u
        } else {
            truncate_bits(truncated as u64, to_width)
        }
    }
}

pub fn eval_int_to_f32(width: u8, signed: bool, bits: u64) -> u32 {
    let val = if signed {
        sign_extend(bits, width) as f32
    } else {
        truncate_bits(bits, width) as f32
    };
    canonicalize_f32(val)
}

pub fn eval_int_to_f64(width: u8, signed: bool, bits: u64) -> u64 {
    let val = if signed {
        sign_extend(bits, width) as f64
    } else {
        truncate_bits(bits, width) as f64
    };
    canonicalize_f64(val)
}

pub fn eval_f32_to_f64(bits: u32) -> u64 {
    canonicalize_f64(f64::from(f32::from_bits(bits)))
}

pub fn eval_f64_to_f32(bits: u64) -> u32 {
    canonicalize_f32(f64::from_bits(bits) as f32)
}

// ============================================================================
// Pure-std Arbitrary-Precision BigInt & ExactFloat (Single-Rounding IEEE-754)
// ============================================================================

#[derive(Debug, Default, Clone, Eq, PartialEq)]
pub struct BigInt {
    pub(super) negative: bool,
    pub(super) limbs: Vec<u32>,
}

//! Deterministic arbitrary-precision numerics and IEEE-754/integer evaluation helpers.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

// --- data_model_version.rs ---
pub const DATA_MODEL_VERSION: &str = "lp64-det-v2";

pub const NUMERIC_SEMANTICS_VERSION: &str = "ieee754-det-v2";

pub const TYPE_RULES_VERSION: &str = "type-rules-v2";

pub const CANONICAL_F32_QNAN: u32 = 0x7fc0_0000;

pub const CANONICAL_F64_QNAN: u64 = 0x7ff8_0000_0000_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FloatClass {
    Finite,
    NegZero,
    PosInf,
    NegInf,
    Nan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarFloatError {
    Malformed,
    Overflow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntFault {
    DivideByZero,
    Overflow,
    ShiftOverflow,
    NegativeShift,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatToIntFault {
    OutOfRangeOrNan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumericIntOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Neg,
    BitAnd,
    BitOr,
    BitXor,
    BitNot,
    Shl,
    Shr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumericFloatOp {
    Add,
    Sub,
    Mul,
    Div,
    Neg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumericComplexOp {
    Add,
    Sub,
    Mul,
    Div,
    Neg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumericCmp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntOverflowPolicy {
    /// C11 signed arithmetic: trap on signed overflow and invalid shift count.
    C11SignedChecked,
    /// C11 unsigned arithmetic: modulo 2^N wrap, trap on shift >= width.
    C11UnsignedWrap,
    /// Go signed/unsigned arithmetic: two's-complement wrap, trap only on negative shift.
    GoWrapping,
}

pub fn canonicalize_f32(value: f32) -> u32 {
    if value.is_nan() {
        CANONICAL_F32_QNAN
    } else {
        value.to_bits()
    }
}

pub fn canonicalize_f64(value: f64) -> u64 {
    if value.is_nan() {
        CANONICAL_F64_QNAN
    } else {
        value.to_bits()
    }
}

pub fn classify_f32(bits: u32) -> FloatClass {
    let val = f32::from_bits(bits);
    if val.is_nan() {
        FloatClass::Nan
    } else if val.is_infinite() {
        if val.is_sign_negative() {
            FloatClass::NegInf
        } else {
            FloatClass::PosInf
        }
    } else if bits == 0x8000_0000 {
        FloatClass::NegZero
    } else {
        FloatClass::Finite
    }
}

pub fn classify_f64(bits: u64) -> FloatClass {
    let val = f64::from_bits(bits);
    if val.is_nan() {
        FloatClass::Nan
    } else if val.is_infinite() {
        if val.is_sign_negative() {
            FloatClass::NegInf
        } else {
            FloatClass::PosInf
        }
    } else if bits == 0x8000_0000_0000_0000 {
        FloatClass::NegZero
    } else {
        FloatClass::Finite
    }
}

pub fn mask_for_bits(bit_width: u8) -> u64 {
    match bit_width {
        8 => 0xff,
        16 => 0xffff,
        32 => 0xffff_ffff,
        64 => u64::MAX,
        _ => unreachable!("valid scalar int width"),
    }
}

pub fn sign_extend(bits: u64, bit_width: u8) -> i64 {
    match bit_width {
        8 => (bits as u8 as i8) as i64,
        16 => (bits as u16 as i16) as i64,
        32 => (bits as u32 as i32) as i64,
        64 => bits as i64,
        _ => unreachable!("valid scalar int width"),
    }
}

pub fn truncate_bits(bits: u64, bit_width: u8) -> u64 {
    bits & mask_for_bits(bit_width)
}

// --- eval_float_to_int_c11_fn.rs ---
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

// ============================================================================
// Pure-std Arbitrary-Precision BigInt & ExactFloat (Single-Rounding IEEE-754)
// ============================================================================

#[derive(Debug, Default, Clone, Eq, PartialEq)]
pub struct BigInt {
    negative: bool,
    limbs: Vec<u32>,
}

// --- eval_int_op_fn.rs ---
pub fn eval_int_op(
    width: u8,
    signed: bool,
    op: NumericIntOp,
    policy: IntOverflowPolicy,
    lhs: u64,
    rhs: u64,
) -> Result<u64, IntFault> {
    let mask = mask_for_bits(width);
    let min_signed = -(1_i128 << (width - 1));
    let max_signed = (1_i128 << (width - 1)) - 1;

    match op {
        NumericIntOp::BitAnd => Ok((lhs & rhs) & mask),
        NumericIntOp::BitOr => Ok((lhs | rhs) & mask),
        NumericIntOp::BitXor => Ok((lhs ^ rhs) & mask),
        NumericIntOp::BitNot => Ok((!lhs) & mask),
        NumericIntOp::Neg => {
            if signed {
                let l = i128::from(sign_extend(lhs, width));
                let res = -l;
                if policy == IntOverflowPolicy::C11SignedChecked
                    && (res < min_signed || res > max_signed)
                {
                    return Err(IntFault::Overflow);
                }
                Ok((res as u64) & mask)
            } else {
                Ok((0_u64.wrapping_sub(lhs & mask)) & mask)
            }
        }
        NumericIntOp::Add => {
            if signed && policy == IntOverflowPolicy::C11SignedChecked {
                let res = i128::from(sign_extend(lhs, width)) + i128::from(sign_extend(rhs, width));
                if res < min_signed || res > max_signed {
                    return Err(IntFault::Overflow);
                }
                Ok((res as u64) & mask)
            } else {
                Ok((lhs.wrapping_add(rhs)) & mask)
            }
        }
        NumericIntOp::Sub => {
            if signed && policy == IntOverflowPolicy::C11SignedChecked {
                let res = i128::from(sign_extend(lhs, width)) - i128::from(sign_extend(rhs, width));
                if res < min_signed || res > max_signed {
                    return Err(IntFault::Overflow);
                }
                Ok((res as u64) & mask)
            } else {
                Ok((lhs.wrapping_sub(rhs)) & mask)
            }
        }
        NumericIntOp::Mul => {
            if signed && policy == IntOverflowPolicy::C11SignedChecked {
                let res = i128::from(sign_extend(lhs, width)) * i128::from(sign_extend(rhs, width));
                if res < min_signed || res > max_signed {
                    return Err(IntFault::Overflow);
                }
                Ok((res as u64) & mask)
            } else {
                Ok((lhs.wrapping_mul(rhs)) & mask)
            }
        }
        NumericIntOp::Div | NumericIntOp::Rem => {
            if signed {
                let l = i128::from(sign_extend(lhs, width));
                let r = i128::from(sign_extend(rhs, width));
                if r == 0 {
                    return Err(IntFault::DivideByZero);
                }
                if l == min_signed && r == -1 {
                    if policy == IntOverflowPolicy::C11SignedChecked {
                        return Err(IntFault::Overflow);
                    }
                    return Ok(if op == NumericIntOp::Div {
                        (min_signed as u64) & mask
                    } else {
                        0
                    });
                }
                let res = if op == NumericIntOp::Div {
                    l / r
                } else {
                    l % r
                };
                Ok((res as u64) & mask)
            } else {
                let l = lhs & mask;
                let r = rhs & mask;
                if r == 0 {
                    return Err(IntFault::DivideByZero);
                }
                let res = if op == NumericIntOp::Div {
                    l / r
                } else {
                    l % r
                };
                Ok(res & mask)
            }
        }
        NumericIntOp::Shl | NumericIntOp::Shr => {
            // rhs is passed as an i64-extended shift count if signed, or u64 if unsigned.
            // Callers pass shift count as i64 in rhs (negative detected when bit 63 set in Go/C11 signed).
            // Convention: rhs is interpreted as signed i64 shift count for negative check.
            let shift_i64 = rhs as i64;
            match policy {
                IntOverflowPolicy::C11SignedChecked | IntOverflowPolicy::C11UnsignedWrap => {
                    if shift_i64 < 0 || shift_i64 >= i64::from(width) {
                        return Err(IntFault::ShiftOverflow);
                    }
                    let shift = shift_i64 as u32;
                    if op == NumericIntOp::Shl {
                        if signed && policy == IntOverflowPolicy::C11SignedChecked {
                            let l = i128::from(sign_extend(lhs, width));
                            if l < 0 {
                                return Err(IntFault::Overflow);
                            }
                            let shifted = l << shift;
                            if shifted > max_signed {
                                return Err(IntFault::Overflow);
                            }
                            Ok((shifted as u64) & mask)
                        } else {
                            Ok(((lhs & mask) << shift) & mask)
                        }
                    } else if signed {
                        Ok(((sign_extend(lhs, width) >> shift) as u64) & mask)
                    } else {
                        Ok(((lhs & mask) >> shift) & mask)
                    }
                }
                IntOverflowPolicy::GoWrapping => {
                    if shift_i64 < 0 {
                        return Err(IntFault::NegativeShift);
                    }
                    if shift_i64 >= i64::from(width) {
                        return if op == NumericIntOp::Shr && signed && sign_extend(lhs, width) < 0 {
                            Ok(mask)
                        } else {
                            Ok(0)
                        };
                    }
                    let shift = shift_i64 as u32;
                    if op == NumericIntOp::Shl {
                        Ok(((lhs & mask) << shift) & mask)
                    } else if signed {
                        Ok(((sign_extend(lhs, width) >> shift) as u64) & mask)
                    } else {
                        Ok(((lhs & mask) >> shift) & mask)
                    }
                }
            }
        }
    }
}

pub fn eval_f32_op(op: NumericFloatOp, lhs_bits: u32, rhs_bits: u32) -> u32 {
    let l = f32::from_bits(lhs_bits);
    let r = f32::from_bits(rhs_bits);
    let result = match op {
        NumericFloatOp::Add => l + r,
        NumericFloatOp::Sub => l - r,
        NumericFloatOp::Mul => l * r,
        NumericFloatOp::Div => l / r,
        NumericFloatOp::Neg => -l,
    };
    canonicalize_f32(result)
}

pub fn eval_f64_op(op: NumericFloatOp, lhs_bits: u64, rhs_bits: u64) -> u64 {
    let l = f64::from_bits(lhs_bits);
    let r = f64::from_bits(rhs_bits);
    let result = match op {
        NumericFloatOp::Add => l + r,
        NumericFloatOp::Sub => l - r,
        NumericFloatOp::Mul => l * r,
        NumericFloatOp::Div => l / r,
        NumericFloatOp::Neg => -l,
    };
    canonicalize_f64(result)
}

pub fn eval_complex128_op(op: NumericComplexOp, lhs: (u64, u64), rhs: (u64, u64)) -> (u64, u64) {
    let (a, b) = (f64::from_bits(lhs.0), f64::from_bits(lhs.1));
    let (c, d) = (f64::from_bits(rhs.0), f64::from_bits(rhs.1));
    let (re, im) = match op {
        NumericComplexOp::Add => (a + c, b + d),
        NumericComplexOp::Sub => (a - c, b - d),
        NumericComplexOp::Neg => (-a, -b),
        NumericComplexOp::Mul => ((a * c) - (b * d), (a * d) + (b * c)),
        NumericComplexOp::Div => complex_div_f64(a, b, c, d),
    };
    (canonicalize_f64(re), canonicalize_f64(im))
}

fn complex_div_f64(a: f64, b: f64, c: f64, d: f64) -> (f64, f64) {
    if c.abs() >= d.abs() {
        if c == 0.0 {
            return (a / c, b / c);
        }
        let r = d / c;
        let denom = c + d * r;
        ((a + b * r) / denom, (b - a * r) / denom)
    } else {
        let r = c / d;
        let denom = d + c * r;
        ((a * r + b) / denom, (b * r - a) / denom)
    }
}

// --- big_int.rs ---
impl BigInt {
    pub fn zero() -> Self {
        Self::default()
    }

    pub fn one() -> Self {
        Self {
            negative: false,
            limbs: vec![1],
        }
    }

    pub fn from_u64(value: u64) -> Self {
        if value == 0 {
            return Self::zero();
        }
        let lo = value as u32;
        let hi = (value >> 32) as u32;
        let mut limbs = vec![lo];
        if hi != 0 {
            limbs.push(hi);
        }
        Self {
            negative: false,
            limbs,
        }
    }

    pub fn from_i64(value: i64) -> Self {
        if value == 0 {
            return Self::zero();
        }
        let negative = value < 0;
        let mag = value.unsigned_abs();
        let mut result = Self::from_u64(mag);
        result.negative = negative;
        result
    }

    pub fn from_u128(value: u128) -> Self {
        if value == 0 {
            return Self::zero();
        }
        let mut limbs = Vec::with_capacity(4);
        let mut remaining = value;
        while remaining != 0 {
            limbs.push(remaining as u32);
            remaining >>= 32;
        }
        Self {
            negative: false,
            limbs,
        }
    }

    pub fn from_radix(digits: &str, radix: u32) -> Option<Self> {
        if digits.is_empty() || !(2..=16).contains(&radix) {
            return None;
        }
        let mut result = Self::zero();
        let base = Self::from_u64(u64::from(radix));
        for ch in digits.chars() {
            let d = ch.to_digit(radix)?;
            result = result.mul(&base).add(&Self::from_u64(u64::from(d)));
        }
        Some(result)
    }

    /// Parses a signed decimal integer string enforcing a hard bit-length budget.
    /// Rejects empty strings, standalone signs, non-ASCII digits, and overflow beyond `max_bits`.
    pub fn parse_decimal_checked(s: &str, max_bits: usize) -> Option<Self> {
        let (neg, digits) = if let Some(rest) = s.strip_prefix('-') {
            (true, rest)
        } else if let Some(rest) = s.strip_prefix('+') {
            (false, rest)
        } else {
            (false, s)
        };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let trimmed = digits.trim_start_matches('0');
        if trimmed.is_empty() {
            return Some(Self::zero());
        }
        if trimmed.len() > max_bits / 3 + 1 {
            return None;
        }
        let mut mag = Self::from_radix(trimmed, 10)?;
        if mag.bit_len() > max_bits {
            return None;
        }
        mag.negative = neg && !mag.limbs.is_empty();
        Some(mag)
    }

    /// Formats the integer in canonical base-10 decimal with no leading zeros (except `"0"`).
    pub fn to_decimal(&self) -> String {
        if self.is_zero() {
            return "0".to_owned();
        }
        let mut limbs = self.limbs.clone();
        let mut chunks: Vec<u32> = Vec::new();
        while !limbs.is_empty() {
            let mut rem = 0_u64;
            for limb in limbs.iter_mut().rev() {
                let cur = (rem << 32) | u64::from(*limb);
                *limb = (cur / 1_000_000_000) as u32;
                rem = cur % 1_000_000_000;
            }
            trim_limbs(&mut limbs);
            chunks.push(rem as u32);
        }
        let mut out = String::new();
        if self.negative {
            out.push('-');
        }
        if let Some(&first) = chunks.last() {
            out.push_str(&first.to_string());
            for &c in chunks[..chunks.len() - 1].iter().rev() {
                out.push_str(&format!("{c:09}"));
            }
        }
        out
    }

    fn new(negative: bool, mut limbs: Vec<u32>) -> Self {
        trim_limbs(&mut limbs);
        Self {
            negative: negative && !limbs.is_empty(),
            limbs,
        }
    }

    pub fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    pub fn is_negative(&self) -> bool {
        self.negative
    }

    pub fn abs(&self) -> Self {
        Self {
            negative: false,
            limbs: self.limbs.clone(),
        }
    }

    pub fn negated(&self) -> Self {
        Self {
            negative: !self.negative && !self.limbs.is_empty(),
            limbs: self.limbs.clone(),
        }
    }

    pub fn bit_len(&self) -> usize {
        let Some(&top) = self.limbs.last() else {
            return 0;
        };
        (self.limbs.len() - 1) * 32 + (32 - top.leading_zeros() as usize)
    }

    pub fn to_u64(&self) -> Option<u64> {
        if self.negative {
            return None;
        }
        match self.limbs.as_slice() {
            [] => Some(0),
            [lo] => Some(u64::from(*lo)),
            [lo, hi] => Some(u64::from(*lo) | (u64::from(*hi) << 32)),
            _ => None,
        }
    }

    pub fn to_i64(&self) -> Option<i64> {
        let mag = self.abs().to_u64()?;
        if self.negative {
            match mag.cmp(&(1_u64 << 63)) {
                std::cmp::Ordering::Equal => Some(i64::MIN),
                std::cmp::Ordering::Less => Some(-(mag as i64)),
                std::cmp::Ordering::Greater => None,
            }
        } else {
            i64::try_from(mag).ok()
        }
    }

    pub fn to_bits_checked(&self, width: u8, signed: bool) -> Option<u64> {
        if signed {
            let v = self.to_i64()?;
            let min = -(1_i128 << (width - 1));
            let max = (1_i128 << (width - 1)) - 1;
            let v128 = i128::from(v);
            if v128 < min || v128 > max {
                return None;
            }
            Some(truncate_bits(v as u64, width))
        } else {
            let v = self.to_u64()?;
            if v > mask_for_bits(width) {
                return None;
            }
            Some(v)
        }
    }

    pub fn add(&self, other: &Self) -> Self {
        self.add_with_sign(other, other.negative)
    }

    pub fn sub(&self, other: &Self) -> Self {
        self.add_with_sign(other, !other.negative)
    }

    fn add_with_sign(&self, other: &Self, other_negative: bool) -> Self {
        if self.negative == other_negative {
            return Self::new(self.negative, add_magnitudes(&self.limbs, &other.limbs));
        }
        if cmp_magnitude(&self.limbs, &other.limbs) == Ordering::Less {
            let mut diff = other.limbs.clone();
            sub_magnitude(&mut diff, &self.limbs);
            Self::new(other_negative, diff)
        } else {
            let mut diff = self.limbs.clone();
            sub_magnitude(&mut diff, &other.limbs);
            Self::new(self.negative, diff)
        }
    }

    pub fn mul(&self, other: &Self) -> Self {
        if self.is_zero() || other.is_zero() {
            return Self::zero();
        }
        let mut product = vec![0; self.limbs.len() + other.limbs.len()];
        for (i, left) in self.limbs.iter().enumerate() {
            let mut carry = 0_u64;
            for (j, right) in other.limbs.iter().enumerate() {
                let slot = &mut product[i + j];
                let val = u64::from(*left) * u64::from(*right) + u64::from(*slot) + carry;
                *slot = val as u32;
                carry = val >> 32;
            }
            product[i + other.limbs.len()] = carry as u32;
        }
        Self::new(self.negative != other.negative, product)
    }

    pub fn div_rem(&self, divisor: &Self) -> Option<(Self, Self)> {
        if divisor.is_zero() {
            return None;
        }
        let mut quotient = vec![0; self.limbs.len()];
        let mut remainder = Vec::new();
        for (index, limb) in self.limbs.iter().copied().enumerate().rev() {
            for bit in (0..32).rev() {
                shift_in_one(&mut remainder, (limb >> bit) & 1);
                if cmp_magnitude(&remainder, &divisor.limbs) != Ordering::Less {
                    sub_magnitude(&mut remainder, &divisor.limbs);
                    quotient[index] |= 1 << bit;
                }
            }
        }
        Some((
            Self::new(self.negative != divisor.negative, quotient),
            Self::new(self.negative, remainder),
        ))
    }

    pub fn shl(&self, shift: usize) -> Self {
        if self.is_zero() || shift == 0 {
            return self.clone();
        }
        let word_shift = shift / 32;
        let bit_shift = shift % 32;
        let mut out = vec![0_u32; word_shift + self.limbs.len() + usize::from(bit_shift != 0)];
        if bit_shift == 0 {
            out[word_shift..word_shift + self.limbs.len()].copy_from_slice(&self.limbs);
        } else {
            let mut carry = 0_u32;
            for (i, &limb) in self.limbs.iter().enumerate() {
                out[word_shift + i] = (limb << bit_shift) | carry;
                carry = limb >> (32 - bit_shift);
            }
            out[word_shift + self.limbs.len()] = carry;
        }
        Self::new(self.negative, out)
    }

    pub fn shr(&self, shift: usize) -> Self {
        if self.is_zero() || shift == 0 {
            return self.clone();
        }
        let word_shift = shift / 32;
        let bit_shift = shift % 32;
        if word_shift >= self.limbs.len() {
            return if self.negative {
                Self::from_i64(-1)
            } else {
                Self::zero()
            };
        }
        let mut out = Vec::with_capacity(self.limbs.len() - word_shift);
        if bit_shift == 0 {
            out.extend_from_slice(&self.limbs[word_shift..]);
        } else {
            for i in word_shift..self.limbs.len() {
                let lo = self.limbs[i] >> bit_shift;
                let hi = self
                    .limbs
                    .get(i + 1)
                    .map_or(0, |&next| next << (32 - bit_shift));
                out.push(lo | hi);
            }
        }
        Self::new(self.negative, out)
    }

    pub fn pow_u32(base: u32, mut exp: u32) -> Self {
        let mut result = Self::one();
        let mut cur = Self::from_u64(u64::from(base));
        while exp > 0 {
            if exp & 1 == 1 {
                result = result.mul(&cur);
            }
            exp >>= 1;
            if exp > 0 {
                cur = cur.mul(&cur);
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::BigInt;

    #[test]
    fn parse_decimal_checked_handles_valid_signed_and_zero() {
        let zero = BigInt::parse_decimal_checked("0", 8).unwrap();
        assert!(zero.is_zero());
        assert!(!zero.is_negative());
        assert_eq!(zero.to_decimal(), "0");

        let neg_zero = BigInt::parse_decimal_checked("-0", 8).unwrap();
        assert!(neg_zero.is_zero());
        assert!(!neg_zero.is_negative());
        assert_eq!(neg_zero.to_decimal(), "0");

        let padded_zero = BigInt::parse_decimal_checked("+000000000000000000", 1).unwrap();
        assert!(padded_zero.is_zero());

        let pos = BigInt::parse_decimal_checked("+42", 8).unwrap();
        assert_eq!(pos.to_decimal(), "42");
        let neg = BigInt::parse_decimal_checked("-12345678901234567890", 128).unwrap();
        assert_eq!(neg.to_decimal(), "-12345678901234567890");
    }

    #[test]
    fn parse_decimal_checked_fast_fails_overflow_and_rejects_invalid() {
        // Huge digit string exceeds max_bits / 3 + 1 without quadratic parsing.
        let huge = "9".repeat(50_000);
        assert!(BigInt::parse_decimal_checked(&huge, 64).is_none());

        // Leading zeros do not trigger false fast-fail when value fits in max_bits.
        let padded = format!("{}255", "0".repeat(100));
        assert_eq!(
            BigInt::parse_decimal_checked(&padded, 8)
                .unwrap()
                .to_decimal(),
            "255"
        );
        // 256 requires 9 bits.
        assert!(BigInt::parse_decimal_checked("256", 8).is_none());

        for bad in ["", "-", "+", "12a3", "1_000", " 42", "42 "] {
            assert!(
                BigInt::parse_decimal_checked(bad, 64).is_none(),
                "expected {bad:?} to be rejected"
            );
        }
    }

    #[test]
    fn to_decimal_round_trips_multi_limb_values() {
        let val = BigInt::from_u128(u128::MAX);
        assert_eq!(val.to_decimal(), "340282366920938463463374607431768211455");
        let parsed = BigInt::parse_decimal_checked(&val.to_decimal(), 128).unwrap();
        assert_eq!(parsed, val);
    }
}

// --- big_int_2.rs ---
impl Ord for BigInt {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.negative, other.negative) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (true, true) => cmp_magnitude(&other.limbs, &self.limbs),
            (false, false) => cmp_magnitude(&self.limbs, &other.limbs),
        }
    }
}

impl PartialOrd for BigInt {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn cmp_magnitude(left: &[u32], right: &[u32]) -> Ordering {
    left.len()
        .cmp(&right.len())
        .then_with(|| left.iter().rev().cmp(right.iter().rev()))
}

fn add_magnitudes(left: &[u32], right: &[u32]) -> Vec<u32> {
    let mut sum = Vec::with_capacity(left.len().max(right.len()) + 1);
    let mut carry = 0_u64;
    for i in 0..left.len().max(right.len()) {
        let l = u64::from(left.get(i).copied().unwrap_or(0));
        let r = u64::from(right.get(i).copied().unwrap_or(0));
        let val = l + r + carry;
        sum.push(val as u32);
        carry = val >> 32;
    }
    if carry != 0 {
        sum.push(carry as u32);
    }
    sum
}

fn sub_magnitude(left: &mut Vec<u32>, right: &[u32]) {
    let mut borrow = false;
    for (i, limb) in left.iter_mut().enumerate() {
        let (diff, u1) = limb.overflowing_sub(right.get(i).copied().unwrap_or(0));
        let (diff, u2) = diff.overflowing_sub(u32::from(borrow));
        *limb = diff;
        borrow = u1 || u2;
    }
    debug_assert!(!borrow);
    trim_limbs(left);
}

fn shift_in_one(limbs: &mut Vec<u32>, mut carry: u32) {
    for limb in limbs.iter_mut() {
        let high = *limb >> 31;
        *limb = (*limb << 1) | carry;
        carry = high;
    }
    if carry != 0 {
        limbs.push(carry);
    }
}

fn trim_limbs(limbs: &mut Vec<u32>) {
    while limbs.last() == Some(&0) {
        limbs.pop();
    }
}

/// Exact rational floating-point value: `(-1)^negative * (num / den) * 2^exp2`.
/// Used for single-rounding decimal/hex literal parsing and Go untyped float constants.
#[derive(Debug, Clone)]
pub struct ExactFloat {
    negative: bool,
    num: BigInt, // >= 0
    den: BigInt, // > 0
    exp2: i64,
    extreme: Option<i8>, // Some(1) = huge magnitude (> 2^4000), Some(-1) = tiny (< 2^-4000)
}

impl ExactFloat {
    pub fn zero(negative: bool) -> Self {
        Self {
            negative,
            num: BigInt::zero(),
            den: BigInt::one(),
            exp2: 0,
            extreme: None,
        }
    }

    pub fn from_bigint(value: &BigInt) -> Self {
        if value.is_zero() {
            return Self::zero(false);
        }
        Self {
            negative: value.is_negative(),
            num: value.abs(),
            den: BigInt::one(),
            exp2: 0,
            extreme: None,
        }
    }

    pub fn is_zero(&self) -> bool {
        self.num.is_zero() && self.extreme.is_none()
    }

    pub fn negated(&self) -> Self {
        let mut copy = self.clone();
        copy.negative = !copy.negative;
        copy
    }

    pub fn parse_decimal(input: &str) -> Result<Self, ScalarFloatError> {
        let s = input.trim();
        if s.is_empty() {
            return Err(ScalarFloatError::Malformed);
        }
        let (negative, rest) = if let Some(r) = s.strip_prefix('-') {
            (true, r)
        } else if let Some(r) = s.strip_prefix('+') {
            (false, r)
        } else {
            (false, s)
        };
        let (mant_str, exp10) = if let Some(idx) = rest.find(['e', 'E']) {
            let exp_part = &rest[idx + 1..];
            if exp_part.is_empty() {
                return Err(ScalarFloatError::Malformed);
            }
            let exp_clean: String = exp_part.chars().filter(|&c| c != '_').collect();
            let parsed_exp: i64 = exp_clean.parse().map_err(|_| ScalarFloatError::Malformed)?;
            (&rest[..idx], parsed_exp)
        } else {
            (rest, 0_i64)
        };

        let mut digits = String::new();
        let mut frac_digits: i64 = 0;
        let mut seen_dot = false;
        let mut any_digit = false;
        for ch in mant_str.chars() {
            match ch {
                '_' => continue,
                '.' if !seen_dot => seen_dot = true,
                '0'..='9' => {
                    any_digit = true;
                    digits.push(ch);
                    if seen_dot {
                        frac_digits += 1;
                    }
                }
                _ => return Err(ScalarFloatError::Malformed),
            }
        }
        if !any_digit {
            return Err(ScalarFloatError::Malformed);
        }
        let trimmed = digits.trim_start_matches('0');
        if trimmed.is_empty() {
            return Ok(Self::zero(negative));
        }
        let mantissa = BigInt::from_radix(trimmed, 10).ok_or(ScalarFloatError::Malformed)?;
        let net_exp10 = exp10.saturating_sub(frac_digits);
        let approx_exp10 = net_exp10.saturating_add(trimmed.len() as i64 - 1);
        if approx_exp10 > 1200 {
            return Ok(Self {
                negative,
                num: BigInt::one(),
                den: BigInt::one(),
                exp2: 0,
                extreme: Some(1),
            });
        }
        if approx_exp10 < -1200 {
            return Ok(Self {
                negative,
                num: BigInt::one(),
                den: BigInt::one(),
                exp2: 0,
                extreme: Some(-1),
            });
        }

        // 10^k = 5^k * 2^k
        let (num, den, exp2) = if net_exp10 >= 0 {
            let p5 = BigInt::pow_u32(5, net_exp10 as u32);
            (mantissa.mul(&p5), BigInt::one(), net_exp10)
        } else {
            let p5 = BigInt::pow_u32(5, (-net_exp10) as u32);
            (mantissa, p5, net_exp10)
        };
        Ok(Self {
            negative,
            num,
            den,
            exp2,
            extreme: None,
        })
    }

    pub fn parse_hex(input: &str) -> Result<Self, ScalarFloatError> {
        let s = input.trim();
        let (negative, rest) = if let Some(r) = s.strip_prefix('-') {
            (true, r)
        } else if let Some(r) = s.strip_prefix('+') {
            (false, r)
        } else {
            (false, s)
        };
        let rest = rest
            .strip_prefix("0x")
            .or_else(|| rest.strip_prefix("0X"))
            .ok_or(ScalarFloatError::Malformed)?;
        let idx = rest.find(['p', 'P']).ok_or(ScalarFloatError::Malformed)?;
        let mant_str = &rest[..idx];
        let exp_str: String = rest[idx + 1..].chars().filter(|&c| c != '_').collect();
        let exp2_base: i64 = exp_str.parse().map_err(|_| ScalarFloatError::Malformed)?;

        let mut hex_digits = String::new();
        let mut frac_hex: i64 = 0;
        let mut seen_dot = false;
        let mut any_digit = false;
        for ch in mant_str.chars() {
            match ch {
                '_' => continue,
                '.' if !seen_dot => seen_dot = true,
                c if c.is_ascii_hexdigit() => {
                    any_digit = true;
                    hex_digits.push(c);
                    if seen_dot {
                        frac_hex += 1;
                    }
                }
                _ => return Err(ScalarFloatError::Malformed),
            }
        }
        if !any_digit {
            return Err(ScalarFloatError::Malformed);
        }
        let trimmed = hex_digits.trim_start_matches('0');
        if trimmed.is_empty() {
            return Ok(Self::zero(negative));
        }
        let mantissa = BigInt::from_radix(trimmed, 16).ok_or(ScalarFloatError::Malformed)?;
        let exp2 = exp2_base.saturating_sub(frac_hex.saturating_mul(4));
        Ok(Self {
            negative,
            num: mantissa,
            den: BigInt::one(),
            exp2,
            extreme: None,
        })
    }

    pub fn add(&self, other: &Self) -> Self {
        if self.is_zero() {
            return other.clone();
        }
        if other.is_zero() {
            return self.clone();
        }
        let common_exp2 = self.exp2.min(other.exp2);
        let l_shift = (self.exp2 - common_exp2) as usize;
        let r_shift = (other.exp2 - common_exp2) as usize;
        let l_signed = signed_from_parts(self.negative, &self.num.shl(l_shift).mul(&other.den));
        let r_signed = signed_from_parts(other.negative, &other.num.shl(r_shift).mul(&self.den));
        let sum = l_signed.add(&r_signed);
        if sum.is_zero() {
            return Self::zero(false);
        }
        Self {
            negative: sum.is_negative(),
            num: sum.abs(),
            den: self.den.mul(&other.den),
            exp2: common_exp2,
            extreme: None,
        }
    }

    pub fn sub(&self, other: &Self) -> Self {
        self.add(&other.negated())
    }
}

// --- mul.rs ---
impl ExactFloat {
    pub fn mul(&self, other: &Self) -> Self {
        let neg = self.negative != other.negative;
        if self.is_zero() || other.is_zero() {
            return Self::zero(neg);
        }
        Self {
            negative: neg,
            num: self.num.mul(&other.num),
            den: self.den.mul(&other.den),
            exp2: self.exp2.saturating_add(other.exp2),
            extreme: None,
        }
    }

    pub fn div(&self, other: &Self) -> Option<Self> {
        if other.is_zero() {
            return None;
        }
        let neg = self.negative != other.negative;
        if self.is_zero() {
            return Some(Self::zero(neg));
        }
        Some(Self {
            negative: neg,
            num: self.num.mul(&other.den),
            den: self.den.mul(&other.num),
            exp2: self.exp2.saturating_sub(other.exp2),
            extreme: None,
        })
    }

    pub fn cmp_exact(&self, other: &Self) -> Ordering {
        if self.is_zero() && other.is_zero() {
            return Ordering::Equal;
        }
        let diff = self.sub(other);
        if diff.is_zero() {
            Ordering::Equal
        } else if diff.negative {
            Ordering::Less
        } else {
            Ordering::Greater
        }
    }

    /// Returns exact integer value if fractional part is strictly zero (for Go untyped float -> int).
    pub fn to_exact_bigint(&self) -> Option<BigInt> {
        if self.is_zero() {
            return Some(BigInt::zero());
        }
        if self.extreme.is_some() {
            return None;
        }
        let (num, den) = if self.exp2 >= 0 {
            (self.num.shl(self.exp2 as usize), self.den.clone())
        } else {
            (self.num.clone(), self.den.shl((-self.exp2) as usize))
        };
        let (q, r) = num.div_rem(&den)?;
        if !r.is_zero() {
            return None;
        }
        Some(if self.negative { q.negated() } else { q })
    }

    pub fn to_f32_bits(&self) -> Result<u32, ScalarFloatError> {
        self.round_to_ieee(24, -126, 127, 127)
            .map(|bits| bits as u32)
    }

    pub fn to_f64_bits(&self) -> Result<u64, ScalarFloatError> {
        self.round_to_ieee(53, -1022, 1023, 1023)
    }

    fn round_to_ieee(
        &self,
        precision: u32,
        e_min: i64,
        e_max: i64,
        bias: i64,
    ) -> Result<u64, ScalarFloatError> {
        let sign_bit = if precision == 24 {
            u64::from(self.negative) << 31
        } else {
            u64::from(self.negative) << 63
        };
        if self.is_zero() {
            return Ok(sign_bit);
        }
        if let Some(ext) = self.extreme {
            return if ext > 0 {
                Err(ScalarFloatError::Overflow)
            } else {
                Ok(sign_bit)
            };
        }

        // Compute unbiased binary exponent e = floor(log2((num/den) * 2^exp2)).
        let mut e = (self.num.bit_len() as i64 - self.den.bit_len() as i64) + self.exp2;
        // Adjust e so that 2^e <= (num/den) * 2^exp2 < 2^(e+1)
        // i.e. num * 2^(exp2 - e) >= den and < 2 * den
        loop {
            let diff = self.exp2 - e;
            let (lhs, rhs) = if diff >= 0 {
                (self.num.shl(diff as usize), self.den.clone())
            } else {
                (self.num.clone(), self.den.shl((-diff) as usize))
            };
            if lhs < rhs {
                e -= 1;
            } else if lhs >= rhs.shl(1) {
                e += 1;
            } else {
                break;
            }
        }

        if e > e_max {
            return Err(ScalarFloatError::Overflow);
        }
        let min_subnormal_exp = e_min - i64::from(precision - 1);
        if e < min_subnormal_exp - 1 {
            return Ok(sign_bit);
        }

        let is_subnormal = e < e_min;
        let target_shift = if is_subnormal {
            -min_subnormal_exp
        } else {
            i64::from(precision - 1) - e
        };
        // Exact scaled value = (num / den) * 2^(exp2 + target_shift)
        let total_shift = self.exp2 + target_shift;
        let (scaled_num, scaled_den) = if total_shift >= 0 {
            (self.num.shl(total_shift as usize), self.den.clone())
        } else {
            (self.num.clone(), self.den.shl((-total_shift) as usize))
        };
        let (quot, rem) = scaled_num.div_rem(&scaled_den).expect("nonzero denom");
        let mut sig = quot.to_u64().expect("significand fits u64");

        // Round to nearest, ties to even
        let twice_rem = rem.shl(1);
        match twice_rem.cmp(&scaled_den) {
            Ordering::Greater => sig += 1,
            Ordering::Equal if (sig & 1) == 1 => sig += 1,
            _ => {}
        }

        let sig_limit = 1_u64 << precision;
        let sub_normal_carry = 1_u64 << (precision - 1);
        let (exp_field, frac) = if is_subnormal {
            if sig >= sub_normal_carry {
                (1_u64, sig & (sub_normal_carry - 1))
            } else {
                (0_u64, sig)
            }
        } else {
            if sig >= sig_limit {
                sig >>= 1;
                e += 1;
                if e > e_max {
                    return Err(ScalarFloatError::Overflow);
                }
            }
            ((e + bias) as u64, sig & (sub_normal_carry - 1))
        };

        let mant_bits = u64::from(precision - 1);
        Ok(sign_bit | (exp_field << mant_bits) | frac)
    }
}

fn signed_from_parts(negative: bool, mag: &BigInt) -> BigInt {
    if negative { mag.negated() } else { mag.clone() }
}

//! Deterministic version constants, IEEE-754 float classification, and
//! exact arbitrary-precision literal rounding (`ExactFloat`).

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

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

// ============================================================================
// Pure-std Arbitrary-Precision BigInt & ExactFloat (Single-Rounding IEEE-754)
// ============================================================================

#[derive(Debug, Default, Clone, Eq, PartialEq)]
pub struct BigInt {
    limbs: Vec<u32>,
}

impl BigInt {
    pub fn zero() -> Self {
        Self::default()
    }

    pub fn one() -> Self {
        Self { limbs: vec![1] }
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
        Self { limbs }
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

    fn new(mut limbs: Vec<u32>) -> Self {
        trim_limbs(&mut limbs);
        Self { limbs }
    }

    pub fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    pub fn bit_len(&self) -> usize {
        let Some(&top) = self.limbs.last() else {
            return 0;
        };
        (self.limbs.len() - 1) * 32 + (32 - top.leading_zeros() as usize)
    }

    pub fn to_u64(&self) -> Option<u64> {
        match self.limbs.as_slice() {
            [] => Some(0),
            [lo] => Some(u64::from(*lo)),
            [lo, hi] => Some(u64::from(*lo) | (u64::from(*hi) << 32)),
            _ => None,
        }
    }

    pub fn add(&self, other: &Self) -> Self {
        Self::new(add_magnitudes(&self.limbs, &other.limbs))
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
        Self::new(product)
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
        Some((Self::new(quotient), Self::new(remainder)))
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
        Self::new(out)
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

impl Ord for BigInt {
    fn cmp(&self, other: &Self) -> Ordering {
        cmp_magnitude(&self.limbs, &other.limbs)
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
/// Used for single-rounding decimal/hex literal parsing.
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

    pub fn is_zero(&self) -> bool {
        self.num.is_zero() && self.extreme.is_none()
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

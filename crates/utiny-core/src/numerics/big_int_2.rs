use super::*;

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

pub(super) fn cmp_magnitude(left: &[u32], right: &[u32]) -> Ordering {
    left.len()
        .cmp(&right.len())
        .then_with(|| left.iter().rev().cmp(right.iter().rev()))
}

pub(super) fn add_magnitudes(left: &[u32], right: &[u32]) -> Vec<u32> {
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

pub(super) fn sub_magnitude(left: &mut Vec<u32>, right: &[u32]) {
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

pub(super) fn shift_in_one(limbs: &mut Vec<u32>, mut carry: u32) {
    for limb in limbs.iter_mut() {
        let high = *limb >> 31;
        *limb = (*limb << 1) | carry;
        carry = high;
    }
    if carry != 0 {
        limbs.push(carry);
    }
}

pub(super) fn trim_limbs(limbs: &mut Vec<u32>) {
    while limbs.last() == Some(&0) {
        limbs.pop();
    }
}

/// Exact rational floating-point value: `(-1)^negative * (num / den) * 2^exp2`.
/// Used for single-rounding decimal/hex literal parsing and Go untyped float constants.
#[derive(Debug, Clone)]
pub struct ExactFloat {
    pub(super) negative: bool,
    pub(super) num: BigInt, // >= 0
    pub(super) den: BigInt, // > 0
    pub(super) exp2: i64,
    pub(super) extreme: Option<i8>, // Some(1) = huge magnitude (> 2^4000), Some(-1) = tiny (< 2^-4000)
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

use super::*;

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

pub(super) fn signed_from_parts(negative: bool, mag: &BigInt) -> BigInt {
    if negative { mag.negated() } else { mag.clone() }
}

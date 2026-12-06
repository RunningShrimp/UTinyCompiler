use super::{BigIntError, DetBigInt, MAX_BIGINT_BITS};

impl DetBigInt {
    pub(super) fn checked_shl_usize(&self, shift: usize) -> Result<Self, BigIntError> {
        if self.is_zero() || shift == 0 {
            return Ok(self.clone());
        }
        if self.bit_len().saturating_add(shift) > MAX_BIGINT_BITS {
            return Err(BigIntError::BudgetExceeded);
        }
        let word_shift = shift / 32;
        let bit_shift = shift % 32;
        let mut out = vec![0_u32; word_shift + self.limbs.len() + usize::from(bit_shift > 0)];
        let mut carry = 0_u32;
        for (i, &limb) in self.limbs.iter().enumerate() {
            if bit_shift == 0 {
                out[i + word_shift] = limb;
            } else {
                out[i + word_shift] = (limb << bit_shift) | carry;
                carry = limb >> (32 - bit_shift);
            }
        }
        if bit_shift > 0 && carry > 0 {
            out[word_shift + self.limbs.len()] = carry;
        }
        let mut res = Self {
            neg: self.neg,
            limbs: out,
        };
        res.normalize()?;
        Ok(res)
    }

    pub fn checked_shl(&self, shift: &Self) -> Result<Self, BigIntError> {
        if shift.is_negative() {
            return Err(BigIntError::NegativeShift);
        }
        let Some(s) = shift.to_u64() else {
            return if self.is_zero() {
                Ok(Self::zero())
            } else {
                Err(BigIntError::BudgetExceeded)
            };
        };
        if s > MAX_BIGINT_BITS as u64 {
            return if self.is_zero() {
                Ok(Self::zero())
            } else {
                Err(BigIntError::BudgetExceeded)
            };
        }
        self.checked_shl_usize(s as usize)
    }

    /// Arithmetic (Python-compatible) right shift: `floor(self / 2^shift)`.
    pub fn checked_shr(&self, shift: &Self) -> Result<Self, BigIntError> {
        if shift.is_negative() {
            return Err(BigIntError::NegativeShift);
        }
        if self.is_zero() {
            return Ok(Self::zero());
        }
        let Some(s) = shift.to_u64() else {
            return Ok(if self.neg {
                Self::from_i64(-1)
            } else {
                Self::zero()
            });
        };
        let shift = s as usize;
        if shift == 0 {
            return Ok(self.clone());
        }
        if shift >= self.bit_len() {
            return Ok(if self.neg {
                Self::from_i64(-1)
            } else {
                Self::zero()
            });
        }
        let word_shift = shift / 32;
        let bit_shift = shift % 32;
        let mut had_dropped_bits = false;
        for i in 0..word_shift {
            if self.limbs[i] != 0 {
                had_dropped_bits = true;
                break;
            }
        }
        if bit_shift > 0 && (self.limbs[word_shift] & ((1_u32 << bit_shift) - 1)) != 0 {
            had_dropped_bits = true;
        }
        let mut out = Vec::with_capacity(self.limbs.len() - word_shift);
        for i in word_shift..self.limbs.len() {
            let lo = self.limbs[i] >> bit_shift;
            let hi = if bit_shift > 0 && i + 1 < self.limbs.len() {
                self.limbs[i + 1] << (32 - bit_shift)
            } else {
                0
            };
            out.push(lo | hi);
        }
        let mut res = Self {
            neg: self.neg,
            limbs: out,
        };
        res.normalize()?;
        if self.neg && had_dropped_bits {
            res = res.checked_sub(&Self::one())?;
        }
        Ok(res)
    }

    /// Two's-complement limb representation of width `len` (sign-extended with `0` or `u32::MAX`).
    fn to_twos_complement(&self, len: usize) -> Vec<u32> {
        let mut out = vec![0_u32; len];
        if !self.neg {
            for (i, &l) in self.limbs.iter().enumerate().take(len) {
                out[i] = l;
            }
        } else {
            let mut carry = 1_u64;
            for (i, slot) in out.iter_mut().enumerate().take(len) {
                let l = *self.limbs.get(i).unwrap_or(&0);
                let inv = u64::from(!l) + carry;
                *slot = inv as u32;
                carry = inv >> 32;
            }
        }
        out
    }

    fn from_twos_complement(mut words: Vec<u32>, neg: bool) -> Result<Self, BigIntError> {
        if neg {
            let mut carry = 1_u64;
            for w in &mut words {
                let inv = u64::from(!*w) + carry;
                *w = inv as u32;
                carry = inv >> 32;
            }
        }
        let mut res = Self { neg, limbs: words };
        res.normalize()?;
        Ok(res)
    }

    pub fn bitand(&self, rhs: &Self) -> Result<Self, BigIntError> {
        let len = self.limbs.len().max(rhs.limbs.len()) + 1;
        let a = self.to_twos_complement(len);
        let b = rhs.to_twos_complement(len);
        let res_neg = self.neg && rhs.neg;
        let words: Vec<u32> = a.iter().zip(&b).map(|(x, y)| x & y).collect();
        Self::from_twos_complement(words, res_neg)
    }

    pub fn bitor(&self, rhs: &Self) -> Result<Self, BigIntError> {
        let len = self.limbs.len().max(rhs.limbs.len()) + 1;
        let a = self.to_twos_complement(len);
        let b = rhs.to_twos_complement(len);
        let res_neg = self.neg || rhs.neg;
        let words: Vec<u32> = a.iter().zip(&b).map(|(x, y)| x | y).collect();
        Self::from_twos_complement(words, res_neg)
    }

    pub fn bitxor(&self, rhs: &Self) -> Result<Self, BigIntError> {
        let len = self.limbs.len().max(rhs.limbs.len()) + 1;
        let a = self.to_twos_complement(len);
        let b = rhs.to_twos_complement(len);
        let res_neg = self.neg ^ rhs.neg;
        let words: Vec<u32> = a.iter().zip(&b).map(|(x, y)| x ^ y).collect();
        Self::from_twos_complement(words, res_neg)
    }

    pub fn bitnot(&self) -> Result<Self, BigIntError> {
        // ~x == -(x + 1)
        Ok(self.checked_add(&Self::one())?.neg())
    }
}

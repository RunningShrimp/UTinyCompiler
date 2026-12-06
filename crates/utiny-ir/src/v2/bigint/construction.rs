use super::{BigIntError, DetBigInt, MAX_BIGINT_BITS, MAX_LIMBS};

impl Default for DetBigInt {
    fn default() -> Self {
        Self::zero()
    }
}

impl DetBigInt {
    pub fn zero() -> Self {
        Self {
            neg: false,
            limbs: Vec::new(),
        }
    }

    pub fn one() -> Self {
        Self {
            neg: false,
            limbs: vec![1],
        }
    }

    pub fn from_u64(v: u64) -> Self {
        if v == 0 {
            return Self::zero();
        }
        let lo = v as u32;
        let hi = (v >> 32) as u32;
        let limbs = if hi == 0 { vec![lo] } else { vec![lo, hi] };
        Self { neg: false, limbs }
    }

    pub fn from_i64(v: i64) -> Self {
        if v == 0 {
            return Self::zero();
        }
        let neg = v < 0;
        let mag = v.unsigned_abs();
        let mut res = Self::from_u64(mag);
        res.neg = neg;
        res
    }

    pub fn from_i128(v: i128) -> Self {
        if v == 0 {
            return Self::zero();
        }
        let neg = v < 0;
        let mut mag = v.unsigned_abs();
        let mut limbs = Vec::new();
        while mag > 0 {
            limbs.push((mag & 0xffff_ffff) as u32);
            mag >>= 32;
        }
        Self { neg, limbs }
    }

    pub(super) fn normalize(&mut self) -> Result<(), BigIntError> {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
        if self.limbs.is_empty() {
            self.neg = false;
        }
        if self.limbs.len() > MAX_LIMBS || self.bit_len() > MAX_BIGINT_BITS {
            return Err(BigIntError::BudgetExceeded);
        }
        Ok(())
    }

    pub fn neg(&self) -> Self {
        if self.is_zero() {
            Self::zero()
        } else {
            Self {
                neg: !self.neg,
                limbs: self.limbs.clone(),
            }
        }
    }

    pub fn abs(&self) -> Self {
        Self {
            neg: false,
            limbs: self.limbs.clone(),
        }
    }

    pub fn to_i64(&self) -> Option<i64> {
        if self.limbs.is_empty() {
            return Some(0);
        }
        if self.limbs.len() > 2 {
            return None;
        }
        let mag = u64::from(self.limbs[0]) | (u64::from(*self.limbs.get(1).unwrap_or(&0)) << 32);
        if self.neg {
            if mag == (i64::MAX as u64) + 1 {
                Some(i64::MIN)
            } else if mag <= i64::MAX as u64 {
                Some(-(mag as i64))
            } else {
                None
            }
        } else if mag <= i64::MAX as u64 {
            Some(mag as i64)
        } else {
            None
        }
    }

    pub fn to_u64(&self) -> Option<u64> {
        if self.neg || self.limbs.len() > 2 {
            return None;
        }
        if self.limbs.is_empty() {
            return Some(0);
        }
        Some(u64::from(self.limbs[0]) | (u64::from(*self.limbs.get(1).unwrap_or(&0)) << 32))
    }

    pub fn to_f64(&self) -> f64 {
        if self.is_zero() {
            return 0.0;
        }
        let mut acc = 0.0_f64;
        for &limb in self.limbs.iter().rev() {
            acc = acc * 4_294_967_296.0 + f64::from(limb);
        }
        if self.neg { -acc } else { acc }
    }
}

use super::{BigIntError, DetBigInt, MAX_LIMBS};

impl DetBigInt {
    pub fn checked_mul(&self, rhs: &Self) -> Result<Self, BigIntError> {
        if self.is_zero() || rhs.is_zero() {
            return Ok(Self::zero());
        }
        if self.limbs.len() + rhs.limbs.len() > MAX_LIMBS + 1 {
            return Err(BigIntError::BudgetExceeded);
        }
        let mut out = vec![0_u32; self.limbs.len() + rhs.limbs.len()];
        for (i, &a) in self.limbs.iter().enumerate() {
            let mut carry = 0_u64;
            let av = u64::from(a);
            for (j, &b) in rhs.limbs.iter().enumerate() {
                let prod = av * u64::from(b) + u64::from(out[i + j]) + carry;
                out[i + j] = prod as u32;
                carry = prod >> 32;
            }
            out[i + rhs.limbs.len()] = (u64::from(out[i + rhs.limbs.len()]) + carry) as u32;
        }
        let mut res = Self {
            neg: self.neg != rhs.neg,
            limbs: out,
        };
        res.normalize()?;
        Ok(res)
    }

    pub fn checked_pow(&self, exp: u32) -> Result<Self, BigIntError> {
        let mut base = self.clone();
        let mut acc = Self::one();
        let mut e = exp;
        while e > 0 {
            if (e & 1) != 0 {
                acc = acc.checked_mul(&base)?;
            }
            e >>= 1;
            if e > 0 {
                base = base.checked_mul(&base)?;
            }
        }
        Ok(acc)
    }
}

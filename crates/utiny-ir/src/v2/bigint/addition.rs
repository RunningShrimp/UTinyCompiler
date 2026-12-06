use std::cmp::Ordering;

use super::{BigIntError, DetBigInt};

impl DetBigInt {
    fn add_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
        let n = a.len().max(b.len());
        let mut out = Vec::with_capacity(n + 1);
        let mut carry = 0_u64;
        for i in 0..n {
            let av = u64::from(*a.get(i).unwrap_or(&0));
            let bv = u64::from(*b.get(i).unwrap_or(&0));
            let s = av + bv + carry;
            out.push(s as u32);
            carry = s >> 32;
        }
        if carry > 0 {
            out.push(carry as u32);
        }
        out
    }

    /// Requires `cmp_mag(a, b) != Ordering::Less`.
    pub(super) fn sub_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
        let mut out = Vec::with_capacity(a.len());
        let mut borrow = 0_i64;
        for (i, &av_u32) in a.iter().enumerate() {
            let av = i64::from(av_u32);
            let bv = i64::from(*b.get(i).unwrap_or(&0));
            let mut diff = av - bv - borrow;
            if diff < 0 {
                diff += 1_i64 << 32;
                borrow = 1;
            } else {
                borrow = 0;
            }
            out.push(diff as u32);
        }
        while out.last() == Some(&0) {
            out.pop();
        }
        out
    }

    pub fn checked_add(&self, rhs: &Self) -> Result<Self, BigIntError> {
        let mut res = if self.neg == rhs.neg {
            Self {
                neg: self.neg,
                limbs: Self::add_mag(&self.limbs, &rhs.limbs),
            }
        } else {
            match Self::cmp_mag(&self.limbs, &rhs.limbs) {
                Ordering::Equal => Self::zero(),
                Ordering::Greater => Self {
                    neg: self.neg,
                    limbs: Self::sub_mag(&self.limbs, &rhs.limbs),
                },
                Ordering::Less => Self {
                    neg: rhs.neg,
                    limbs: Self::sub_mag(&rhs.limbs, &self.limbs),
                },
            }
        };
        res.normalize()?;
        Ok(res)
    }

    pub fn checked_sub(&self, rhs: &Self) -> Result<Self, BigIntError> {
        self.checked_add(&rhs.neg())
    }
}

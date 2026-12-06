use std::cmp::Ordering;

use super::{BigIntError, DetBigInt};

impl DetBigInt {
    pub(super) fn div_rem_small(&self, divisor: u32) -> (Vec<u32>, u32) {
        let mut q = vec![0_u32; self.limbs.len()];
        let mut rem = 0_u64;
        let d = u64::from(divisor);
        for i in (0..self.limbs.len()).rev() {
            let cur = (rem << 32) | u64::from(self.limbs[i]);
            q[i] = (cur / d) as u32;
            rem = cur % d;
        }
        while q.last() == Some(&0) {
            q.pop();
        }
        (q, rem as u32)
    }

    /// Truncated division & remainder (like C/Rust): `q * rhs + r == self`, `r` has sign of `self`.
    pub fn trunc_div_mod(&self, rhs: &Self) -> Result<(Self, Self), BigIntError> {
        if rhs.is_zero() {
            return Err(BigIntError::DivisionByZero);
        }
        if self.is_zero() {
            return Ok((Self::zero(), Self::zero()));
        }
        if Self::cmp_mag(&self.limbs, &rhs.limbs) == Ordering::Less {
            return Ok((Self::zero(), self.clone()));
        }
        if rhs.limbs.len() == 1 {
            let (ql, rem) = self.div_rem_small(rhs.limbs[0]);
            let mut q = Self {
                neg: self.neg != rhs.neg,
                limbs: ql,
            };
            let mut r = Self::from_u64(u64::from(rem));
            r.neg = self.neg && !r.is_zero();
            q.normalize()?;
            r.normalize()?;
            return Ok((q, r));
        }
        // Binary long division on magnitude (simple, exact, deterministic, bounded by MAX_BIGINT_BITS).
        let total_bits = self.bit_len();
        let mut q_limbs = vec![0_u32; self.limbs.len()];
        let mut rem = Self::zero();
        let rhs_abs = rhs.abs();
        for bit_idx in (0..total_bits).rev() {
            rem = rem.checked_shl_usize(1)?;
            let word = bit_idx / 32;
            let bit = bit_idx % 32;
            if ((self.limbs[word] >> bit) & 1) != 0 {
                if rem.limbs.is_empty() {
                    rem.limbs.push(1);
                } else {
                    rem.limbs[0] |= 1;
                }
            }
            if Self::cmp_mag(&rem.limbs, &rhs_abs.limbs) != Ordering::Less {
                rem.limbs = Self::sub_mag(&rem.limbs, &rhs_abs.limbs);
                q_limbs[word] |= 1_u32 << bit;
            }
        }
        let mut q = Self {
            neg: self.neg != rhs.neg,
            limbs: q_limbs,
        };
        rem.neg = self.neg && !rem.limbs.is_empty();
        q.normalize()?;
        rem.normalize()?;
        Ok((q, rem))
    }

    /// Python floor division & modulo: `q = floor(self / rhs)`, `r = self - q * rhs` (same sign as `rhs`).
    pub fn floor_div_mod(&self, rhs: &Self) -> Result<(Self, Self), BigIntError> {
        let (mut q, mut r) = self.trunc_div_mod(rhs)?;
        if !r.is_zero() && (r.neg != rhs.neg) {
            q = q.checked_sub(&Self::one())?;
            r = r.checked_add(rhs)?;
        }
        Ok((q, r))
    }
}

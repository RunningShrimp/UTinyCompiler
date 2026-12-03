//! Pure-`std` deterministic arbitrary-precision signed integer (`DetBigInt`, `ADR-017 §2.2`).
//!
//! Uses canonical sign-magnitude representation with little-endian base-`2^32` limbs,
//! zero leading zero limbs, non-negative zero, and hard `MAX_BIGINT_BITS = 65_536` cap.

use std::cmp::Ordering;
use std::fmt;

use serde::{Deserialize, Serialize};

pub const MAX_BIGINT_BITS: usize = 65_536;
const MAX_LIMBS: usize = MAX_BIGINT_BITS / 32;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DetBigInt {
    neg: bool,
    /// Little-endian base-2^32 magnitude limbs, normalized (no trailing zero limbs).
    limbs: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BigIntError {
    BudgetExceeded,
    DivisionByZero,
    NegativeShift,
    InvalidLiteral,
}

impl Default for DetBigInt {
    fn default() -> Self {
        Self::zero()
    }
}

impl fmt::Display for DetBigInt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_decimal())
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

    pub fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    pub fn is_negative(&self) -> bool {
        self.neg && !self.limbs.is_empty()
    }

    pub fn bit_len(&self) -> usize {
        match self.limbs.last() {
            None => 0,
            Some(&top) => (self.limbs.len() - 1) * 32 + (32 - top.leading_zeros() as usize),
        }
    }

    fn normalize(&mut self) -> Result<(), BigIntError> {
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

    pub fn parse_decimal(s: &str) -> Result<Self, BigIntError> {
        Self::parse_radix(s, 10)
    }

    pub fn parse_radix(s: &str, radix: u32) -> Result<Self, BigIntError> {
        if !(2..=36).contains(&radix) {
            return Err(BigIntError::InvalidLiteral);
        }
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Err(BigIntError::InvalidLiteral);
        }
        let (neg, rest) = if let Some(r) = trimmed.strip_prefix('-') {
            (true, r)
        } else if let Some(r) = trimmed.strip_prefix('+') {
            (false, r)
        } else {
            (false, trimmed)
        };
        if rest.is_empty() {
            return Err(BigIntError::InvalidLiteral);
        }
        let mut acc = Self::zero();
        let mut saw_digit = false;
        for ch in rest.chars() {
            if ch == '_' {
                continue;
            }
            let d = ch.to_digit(radix).ok_or(BigIntError::InvalidLiteral)?;
            saw_digit = true;
            acc.mul_add_small(radix, d)?;
        }
        if !saw_digit {
            return Err(BigIntError::InvalidLiteral);
        }
        acc.neg = neg && !acc.limbs.is_empty();
        acc.normalize()?;
        Ok(acc)
    }

    fn mul_add_small(&mut self, mul: u32, add: u32) -> Result<(), BigIntError> {
        let mut carry = u64::from(add);
        let m = u64::from(mul);
        for limb in &mut self.limbs {
            let v = u64::from(*limb) * m + carry;
            *limb = v as u32;
            carry = v >> 32;
        }
        if carry > 0 {
            self.limbs.push(carry as u32);
        }
        self.normalize()
    }

    fn div_rem_small(&self, divisor: u32) -> (Vec<u32>, u32) {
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

    pub fn to_decimal(&self) -> String {
        if self.is_zero() {
            return "0".to_owned();
        }
        let mut cur = self.abs();
        let mut chunks: Vec<u32> = Vec::new();
        while !cur.limbs.is_empty() {
            let (q, rem) = cur.div_rem_small(1_000_000_000);
            chunks.push(rem);
            cur.limbs = q;
        }
        let mut out = String::new();
        if self.neg {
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

    fn cmp_mag(a: &[u32], b: &[u32]) -> Ordering {
        match a.len().cmp(&b.len()) {
            Ordering::Equal => {
                for (&x, &y) in a.iter().rev().zip(b.iter().rev()) {
                    match x.cmp(&y) {
                        Ordering::Equal => continue,
                        ord => return ord,
                    }
                }
                Ordering::Equal
            }
            ord => ord,
        }
    }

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
    fn sub_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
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

    fn checked_shl_usize(&self, shift: usize) -> Result<Self, BigIntError> {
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

impl Ord for DetBigInt {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.is_negative(), other.is_negative()) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => Self::cmp_mag(&self.limbs, &other.limbs),
            (true, true) => Self::cmp_mag(&other.limbs, &self.limbs),
        }
    }
}

impl PartialOrd for DetBigInt {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

use super::*;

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

use super::{BigIntError, DetBigInt};

impl DetBigInt {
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
}

use std::cmp::Ordering;

#[derive(Default, Eq, PartialEq)]
pub(super) struct Integer {
    negative: bool,
    // Store the magnitude in little-endian base 2^32, with no high zero limbs.
    limbs: Vec<u32>,
}

impl Integer {
    pub(super) fn from_decimal(digits: &str) -> Self {
        let mut limbs = Vec::new();
        let first = (digits.len() - 1) % 9 + 1;
        let (leading, remaining) = digits.split_at(first);
        let mut carry = leading.parse::<u32>().expect("validated decimal digits");
        if carry != 0 {
            limbs.push(carry);
        }
        for chunk in remaining.as_bytes().chunks_exact(9) {
            carry = chunk
                .iter()
                .fold(0, |value, digit| value * 10 + u32::from(*digit - b'0'));
            for limb in &mut limbs {
                let next = u64::from(*limb) * 1_000_000_000 + u64::from(carry);
                *limb = next as u32;
                carry = (next >> 32) as u32;
            }
            if carry != 0 {
                limbs.push(carry);
            }
        }
        Self::new(false, limbs)
    }

    fn new(negative: bool, mut limbs: Vec<u32>) -> Self {
        trim(&mut limbs);
        Self {
            negative: negative && !limbs.is_empty(),
            limbs,
        }
    }

    pub(super) fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    pub(super) fn as_i32(&self) -> Option<i32> {
        match self.limbs.as_slice() {
            [] => Some(0),
            [limb] => {
                let value = i64::from(*limb);
                i32::try_from(if self.negative { -value } else { value }).ok()
            }
            _ => None,
        }
    }

    pub(super) fn negated(mut self) -> Self {
        self.negative = !self.negative && !self.is_zero();
        self
    }

    pub(super) fn add(&self, other: &Self) -> Self {
        self.add_with_sign(other, other.negative)
    }

    pub(super) fn sub(&self, other: &Self) -> Self {
        self.add_with_sign(other, !other.negative)
    }

    fn add_with_sign(&self, other: &Self, other_negative: bool) -> Self {
        if self.negative == other_negative {
            return Self::new(self.negative, add_magnitudes(&self.limbs, &other.limbs));
        }
        if cmp_magnitude(&self.limbs, &other.limbs) == Ordering::Less {
            let mut difference = other.limbs.clone();
            sub_magnitude(&mut difference, &self.limbs);
            Self::new(other_negative, difference)
        } else {
            let mut difference = self.limbs.clone();
            sub_magnitude(&mut difference, &other.limbs);
            Self::new(self.negative, difference)
        }
    }

    pub(super) fn mul(&self, other: &Self) -> Self {
        if self.is_zero() || other.is_zero() {
            return Self::default();
        }
        let mut product = vec![0; self.limbs.len() + other.limbs.len()];
        for (index, left) in self.limbs.iter().enumerate() {
            let mut carry = 0;
            for (position, right) in other.limbs.iter().enumerate() {
                let limb = &mut product[index + position];
                let value = u64::from(*left) * u64::from(*right) + u64::from(*limb) + carry;
                *limb = value as u32;
                carry = value >> 32;
            }
            product[index + other.limbs.len()] = carry as u32;
        }
        Self::new(self.negative != other.negative, product)
    }

    pub(super) fn div_rem(&self, divisor: &Self) -> (Self, Self) {
        debug_assert!(
            !divisor.is_zero(),
            "constant divisor is checked by the frontend"
        );
        let mut quotient = vec![0; self.limbs.len()];
        let mut remainder = Vec::new();
        // Bring down one bit at a time. The previous remainder was below the divisor,
        // so at most one subtraction is needed for the next quotient bit.
        for (index, limb) in self.limbs.iter().copied().enumerate().rev() {
            for bit in (0..32).rev() {
                shift_in(&mut remainder, (limb >> bit) & 1);
                if cmp_magnitude(&remainder, &divisor.limbs) != Ordering::Less {
                    sub_magnitude(&mut remainder, &divisor.limbs);
                    quotient[index] |= 1 << bit;
                }
            }
        }
        (
            Self::new(self.negative != divisor.negative, quotient),
            Self::new(self.negative, remainder),
        )
    }
}

impl Ord for Integer {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.negative, other.negative) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (true, true) => cmp_magnitude(&other.limbs, &self.limbs),
            (false, false) => cmp_magnitude(&self.limbs, &other.limbs),
        }
    }
}

impl PartialOrd for Integer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn cmp_magnitude(left: &[u32], right: &[u32]) -> Ordering {
    left.len()
        .cmp(&right.len())
        .then_with(|| left.iter().rev().cmp(right.iter().rev()))
}

fn add_magnitudes(left: &[u32], right: &[u32]) -> Vec<u32> {
    let mut sum = Vec::new();
    let mut carry = 0;
    for index in 0..left.len().max(right.len()) {
        let left = u64::from(left.get(index).copied().unwrap_or(0));
        let right = u64::from(right.get(index).copied().unwrap_or(0));
        let value = left + right + carry;
        sum.push(value as u32);
        carry = value >> 32;
    }
    if carry != 0 {
        sum.push(carry as u32);
    }
    sum
}

fn sub_magnitude(left: &mut Vec<u32>, right: &[u32]) {
    let mut borrow = false;
    for (index, limb) in left.iter_mut().enumerate() {
        let (difference, underflow) = limb.overflowing_sub(right.get(index).copied().unwrap_or(0));
        let (difference, borrow_underflow) = difference.overflowing_sub(u32::from(borrow));
        *limb = difference;
        borrow = underflow || borrow_underflow;
    }
    debug_assert!(
        !borrow,
        "subtract the smaller magnitude from the larger one"
    );
    trim(left);
}

fn shift_in(limbs: &mut Vec<u32>, mut carry: u32) {
    for limb in limbs.iter_mut() {
        let high_bit = *limb >> 31;
        *limb = (*limb << 1) | carry;
        carry = high_bit;
    }
    if carry != 0 {
        limbs.push(carry);
    }
}

fn trim(limbs: &mut Vec<u32>) {
    while limbs.last() == Some(&0) {
        limbs.pop();
    }
}

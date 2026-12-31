//! Software IEEE-754 80-bit `x86_fp80` (`long double`) literal parsing, arithmetic,
//! and integer/float conversion engine (explicit imports only).

use crate::c_v2::hex_digit;

pub(super) fn parse_hex_float(s: &str) -> Result<f64, String> {
    let rest = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .ok_or_else(|| format!("invalid hex float `{s}`"))?;
    let (mant, exp_str) = match rest.find(['p', 'P']) {
        Some(idx) => (&rest[..idx], Some(&rest[idx + 1..])),
        None => (rest, None),
    };
    let (int_part, frac_part) = match mant.split_once('.') {
        Some((a, b)) => (a, b),
        None => (mant, ""),
    };
    if int_part.is_empty() && frac_part.is_empty() {
        return Err(format!("invalid hexadecimal floating constant `{s}`"));
    }
    let exp_val: i64 = match exp_str {
        Some(es) => {
            if let Ok(v) = es.parse::<i64>() {
                v
            } else if es.starts_with('-') {
                i64::MIN / 4
            } else {
                i64::MAX / 4
            }
        }
        None => 0,
    };

    // Collect binary bits starting from the first nonzero hex digit.
    let mut bits: Vec<bool> = Vec::with_capacity((int_part.len() + frac_part.len()) * 4);
    let mut msb_exp: Option<i64> = None;
    for (idx, b) in int_part.bytes().enumerate() {
        let d = hex_digit(b).ok_or_else(|| format!("invalid hex digit in `{s}`"))?;
        let base_e = 4 * ((int_part.len() - 1 - idx) as i64);
        for shift in (0..4).rev() {
            let bit = ((d >> shift) & 1) != 0;
            if msb_exp.is_none() {
                if bit {
                    msb_exp = Some(base_e + shift as i64);
                    bits.push(true);
                }
            } else {
                bits.push(bit);
            }
        }
    }
    for (idx, b) in frac_part.bytes().enumerate() {
        let d = hex_digit(b).ok_or_else(|| format!("invalid hex digit in `{s}`"))?;
        let base_e = -4 * ((idx + 1) as i64);
        for shift in (0..4).rev() {
            let bit = ((d >> shift) & 1) != 0;
            if msb_exp.is_none() {
                if bit {
                    msb_exp = Some(base_e + shift as i64);
                    bits.push(true);
                }
            } else {
                bits.push(bit);
            }
        }
    }

    let Some(first_e) = msb_exp else {
        return Ok(0.0);
    };
    let mut e = exp_val.saturating_add(first_e);
    if e > 1023 {
        return Ok(f64::INFINITY);
    }

    let bit_at = |i: usize| -> bool { bits.get(i).copied().unwrap_or(false) };
    let any_from =
        |start: usize| -> bool { start < bits.len() && bits[start..].iter().any(|&b| b) };

    if e >= -1022 {
        // Normal IEEE-754 binary64: 53 significand bits (leading 1 implicit).
        let mut sig: u64 = 0;
        for i in 0..53usize {
            sig = (sig << 1) | u64::from(bit_at(i));
        }
        let round_bit = bit_at(53);
        let sticky = any_from(54);
        if round_bit && (sticky || (sig & 1) == 1) {
            sig += 1;
            if sig == (1u64 << 53) {
                sig >>= 1;
                e += 1;
                if e > 1023 {
                    return Ok(f64::INFINITY);
                }
            }
        }
        let biased = (e + 1023) as u64;
        let raw_bits = (biased << 52) | (sig & ((1u64 << 52) - 1));
        Ok(f64::from_bits(raw_bits))
    } else {
        // Subnormal or underflow to zero.
        let shift = (-1022 - e) as usize;
        if shift > 53 {
            return Ok(0.0);
        }
        let kept = 53 - shift;
        let mut sig: u64 = 0;
        for i in 0..kept {
            sig = (sig << 1) | u64::from(bit_at(i));
        }
        let round_bit = bit_at(kept);
        let sticky = any_from(kept + 1);
        if round_bit && (sticky || (sig & 1) == 1) {
            sig += 1;
        }
        Ok(f64::from_bits(sig))
    }
}

const F80_SIGN_BIT: u128 = 1u128 << 79;
const F80_INF: u128 = 0x7FFF_8000_0000_0000_0000;
const F80_QNAN: u128 = 0x7FFF_C000_0000_0000_0000;

/// Converts an IEEE-754 `f64` into an exact 80-bit `x86_fp80` bit pattern (`(se << 64) | sig`).
pub fn f64_to_f80_bits(f: f64) -> u128 {
    let raw = f.to_bits();
    let sign = u128::from(raw >> 63) << 79;
    let exp = ((raw >> 52) & 0x7FF) as i32;
    let frac = raw & ((1u64 << 52) - 1);
    if exp == 0x7FF {
        return if frac == 0 {
            sign | F80_INF
        } else {
            sign | F80_QNAN
        };
    }
    if exp == 0 {
        if frac == 0 {
            return sign;
        }
        let lz = frac.leading_zeros() as i32;
        let e = -1074 + (63 - lz);
        let biased = (e + 16383) as u128;
        let sig = u128::from(frac << lz);
        return sign | (biased << 64) | sig;
    }
    let biased = (exp - 1023 + 16383) as u128;
    let sig = u128::from((1u64 << 63) | (frac << 11));
    sign | (biased << 64) | sig
}

/// Converts an unsigned 128-bit integer to `x86_fp80` with round-to-nearest-even.
pub fn u128_to_f80_bits(v: u128) -> u128 {
    if v == 0 {
        return 0;
    }
    let msb = 127 - v.leading_zeros() as i32;
    let mut e = msb;
    let sig = if msb <= 63 {
        (v << (63 - msb)) as u64
    } else {
        let shift = msb - 63;
        let mut s = (v >> shift) as u64;
        let rem_mask = (1u128 << shift) - 1;
        let rem = v & rem_mask;
        let half = 1u128 << (shift - 1);
        if rem > half || (rem == half && (s & 1) == 1) {
            let (s2, ov) = s.overflowing_add(1);
            if ov {
                e += 1;
                1u64 << 63
            } else {
                s = s2;
                s
            }
        } else {
            s
        }
    };
    (((e + 16383) as u128) << 64) | u128::from(sig)
}

/// Converts a signed 128-bit integer to `x86_fp80` with round-to-nearest-even.
pub fn i128_to_f80_bits(v: i128) -> u128 {
    if v < 0 {
        F80_SIGN_BIT | u128_to_f80_bits(v.unsigned_abs())
    } else {
        u128_to_f80_bits(v as u128)
    }
}

fn finish_f80(mut e: i64, mut sig: u64, round_up: bool) -> u128 {
    if e >= -16382 {
        if round_up {
            let (s2, ov) = sig.overflowing_add(1);
            if ov {
                sig = 1u64 << 63;
                e += 1;
                if e > 16383 {
                    return F80_INF;
                }
            } else {
                sig = s2;
            }
        }
        (((e + 16383) as u128) << 64) | u128::from(sig)
    } else {
        if round_up {
            sig = sig.saturating_add(1);
        }
        if sig == (1u64 << 63) {
            (1u128 << 64) | u128::from(sig)
        } else {
            u128::from(sig)
        }
    }
}

pub(super) fn parse_hex_f80(s: &str) -> Result<u128, String> {
    let rest = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .ok_or_else(|| format!("invalid hex float `{s}`"))?;
    let (mant, exp_str) = match rest.find(['p', 'P']) {
        Some(idx) => (&rest[..idx], Some(&rest[idx + 1..])),
        None => (rest, None),
    };
    let (int_part, frac_part) = match mant.split_once('.') {
        Some((a, b)) => (a, b),
        None => (mant, ""),
    };
    if int_part.is_empty() && frac_part.is_empty() {
        return Err(format!("invalid hexadecimal floating constant `{s}`"));
    }
    let exp_val: i64 = match exp_str {
        Some(es) => {
            if let Ok(v) = es.parse::<i64>() {
                v
            } else if es.starts_with('-') {
                i64::MIN / 4
            } else {
                i64::MAX / 4
            }
        }
        None => 0,
    };
    let mut bits: Vec<bool> = Vec::with_capacity((int_part.len() + frac_part.len()) * 4);
    let mut msb_exp: Option<i64> = None;
    for (idx, b) in int_part.bytes().enumerate() {
        let d = hex_digit(b).ok_or_else(|| format!("invalid hex digit in `{s}`"))?;
        let base_e = 4 * ((int_part.len() - 1 - idx) as i64);
        for shift in (0..4).rev() {
            let bit = ((d >> shift) & 1) != 0;
            if msb_exp.is_none() {
                if bit {
                    msb_exp = Some(base_e + shift as i64);
                    bits.push(true);
                }
            } else {
                bits.push(bit);
            }
        }
    }
    for (idx, b) in frac_part.bytes().enumerate() {
        let d = hex_digit(b).ok_or_else(|| format!("invalid hex digit in `{s}`"))?;
        let base_e = -4 * ((idx + 1) as i64);
        for shift in (0..4).rev() {
            let bit = ((d >> shift) & 1) != 0;
            if msb_exp.is_none() {
                if bit {
                    msb_exp = Some(base_e + shift as i64);
                    bits.push(true);
                }
            } else {
                bits.push(bit);
            }
        }
    }
    let Some(first_e) = msb_exp else {
        return Ok(0);
    };
    let e = exp_val.saturating_add(first_e);
    if e > 16383 {
        return Ok(F80_INF);
    }
    if e < -16446 {
        return Ok(0);
    }
    let kept = if e >= -16382 {
        64usize
    } else {
        (64 - (-16382 - e)) as usize
    };
    let bit_at = |i: usize| -> bool { bits.get(i).copied().unwrap_or(false) };
    let any_from =
        |start: usize| -> bool { start < bits.len() && bits[start..].iter().any(|&b| b) };
    let mut sig: u64 = 0;
    for i in 0..kept {
        sig = (sig << 1) | u64::from(bit_at(i));
    }
    let round_bit = bit_at(kept);
    let sticky = any_from(kept + 1);
    let round_up = round_bit && (sticky || (sig & 1) == 1);
    Ok(finish_f80(e, sig, round_up))
}

#[derive(Clone)]
struct BigUint {
    limbs: Vec<u32>,
}

impl BigUint {
    fn from_u32(v: u32) -> Self {
        if v == 0 {
            Self { limbs: Vec::new() }
        } else {
            Self { limbs: vec![v] }
        }
    }

    fn trim(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    fn bit_len(&self) -> usize {
        match self.limbs.last() {
            None => 0,
            Some(&top) => (self.limbs.len() - 1) * 32 + (32 - top.leading_zeros() as usize),
        }
    }

    fn mul_add_u32(&mut self, mul: u32, add: u32) {
        let mut carry = u64::from(add);
        let m = u64::from(mul);
        for l in &mut self.limbs {
            let prod = u64::from(*l) * m + carry;
            *l = prod as u32;
            carry = prod >> 32;
        }
        if carry != 0 {
            self.limbs.push(carry as u32);
        }
        self.trim();
    }

    fn mul(&self, rhs: &Self) -> Self {
        if self.is_zero() || rhs.is_zero() {
            return Self { limbs: Vec::new() };
        }
        let mut out = vec![0u32; self.limbs.len() + rhs.limbs.len()];
        for (i, &a) in self.limbs.iter().enumerate() {
            let mut carry = 0u64;
            let av = u64::from(a);
            for (j, &b) in rhs.limbs.iter().enumerate() {
                let cur = u64::from(out[i + j]) + av * u64::from(b) + carry;
                out[i + j] = cur as u32;
                carry = cur >> 32;
            }
            if carry != 0 {
                out[i + rhs.limbs.len()] = out[i + rhs.limbs.len()].wrapping_add(carry as u32);
            }
        }
        let mut res = Self { limbs: out };
        res.trim();
        res
    }

    fn pow5(mut exp: u32) -> Self {
        let mut base = Self::from_u32(5);
        let mut acc = Self::from_u32(1);
        while exp > 0 {
            if (exp & 1) != 0 {
                acc = acc.mul(&base);
            }
            exp >>= 1;
            if exp > 0 {
                base = base.mul(&base);
            }
        }
        acc
    }

    fn shl_assign(&mut self, bits: usize) {
        if bits == 0 || self.is_zero() {
            return;
        }
        let words = bits / 32;
        let rem = bits % 32;
        if rem == 0 {
            self.limbs.splice(0..0, std::iter::repeat_n(0, words));
            return;
        }
        let mut new_limbs = vec![0u32; words + self.limbs.len() + 1];
        let mut carry = 0u32;
        for (i, &l) in self.limbs.iter().enumerate() {
            new_limbs[words + i] = (l << rem) | carry;
            carry = l >> (32 - rem);
        }
        new_limbs[words + self.limbs.len()] = carry;
        self.limbs = new_limbs;
        self.trim();
    }

    fn cmp_mag(&self, rhs: &Self) -> std::cmp::Ordering {
        if self.limbs.len() != rhs.limbs.len() {
            return self.limbs.len().cmp(&rhs.limbs.len());
        }
        for i in (0..self.limbs.len()).rev() {
            if self.limbs[i] != rhs.limbs[i] {
                return self.limbs[i].cmp(&rhs.limbs[i]);
            }
        }
        std::cmp::Ordering::Equal
    }

    fn sub_assign(&mut self, rhs: &Self) {
        let mut borrow = 0i64;
        for i in 0..self.limbs.len() {
            let a = i64::from(self.limbs[i]);
            let b = i64::from(rhs.limbs.get(i).copied().unwrap_or(0));
            let diff = a - b - borrow;
            if diff < 0 {
                self.limbs[i] = (diff + (1i64 << 32)) as u32;
                borrow = 1;
            } else {
                self.limbs[i] = diff as u32;
                borrow = 0;
            }
        }
        self.trim();
    }
}

pub(super) fn parse_dec_f80(s: &str) -> Result<u128, String> {
    let (mant, exp_str) = match s.find(['e', 'E']) {
        Some(idx) => (&s[..idx], Some(&s[idx + 1..])),
        None => (s, None),
    };
    let (int_part, frac_part) = match mant.split_once('.') {
        Some((a, b)) => (a, b),
        None => (mant, ""),
    };
    let mut digits: Vec<u8> = Vec::with_capacity(int_part.len() + frac_part.len());
    for b in int_part.bytes().chain(frac_part.bytes()) {
        if !b.is_ascii_digit() {
            return Err(format!("invalid decimal floating literal `{s}`"));
        }
        digits.push(b);
    }
    let first_nz = digits.iter().position(|&b| b != b'0');
    let Some(start) = first_nz else {
        if let Some(es) = exp_str {
            let body = es
                .strip_prefix('+')
                .or_else(|| es.strip_prefix('-'))
                .unwrap_or(es);
            if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
                return Err(format!("invalid decimal floating literal `{s}`"));
            }
        }
        return Ok(0);
    };
    let parsed_exp: i64 = match exp_str {
        Some(es) => {
            if let Ok(v) = es.parse::<i64>() {
                v
            } else if es.starts_with('-') {
                return Ok(0);
            } else {
                return Ok(F80_INF);
            }
        }
        None => 0,
    };
    let last_nz = digits.iter().rposition(|&b| b != b'0').unwrap_or(start);
    let trimmed = &digits[start..=last_nz];
    let dropped_trailing = (digits.len() - 1 - last_nz) as i64;
    let exp10 = parsed_exp
        .saturating_sub(frac_part.len() as i64)
        .saturating_add(dropped_trailing);
    let l = trimmed.len() as i64;
    if l.saturating_add(exp10) > 4934 {
        return Ok(F80_INF);
    }
    if l.saturating_sub(1).saturating_add(exp10) < -4953 {
        return Ok(0);
    }

    let mut mant_big = BigUint::from_u32(0);
    for chunk in trimmed.chunks(9) {
        let mut mul = 1u32;
        let mut val = 0u32;
        for &b in chunk {
            mul *= 10;
            val = val * 10 + u32::from(b - b'0');
        }
        mant_big.mul_add_u32(mul, val);
    }

    let (mut num, mut den, bin_exp) = if exp10 >= 0 {
        let p5 = BigUint::pow5(exp10 as u32);
        (mant_big.mul(&p5), BigUint::from_u32(1), exp10)
    } else {
        let p5 = BigUint::pow5((-exp10) as u32);
        (mant_big, p5, exp10)
    };

    let diff = num.bit_len() as i64 - den.bit_len() as i64;
    if diff > 0 {
        den.shl_assign(diff as usize);
    } else if diff < 0 {
        num.shl_assign((-diff) as usize);
    }
    let mut e = bin_exp.saturating_add(diff);
    if num.cmp_mag(&den) == std::cmp::Ordering::Less {
        num.shl_assign(1);
        e -= 1;
    }
    if e > 16383 {
        return Ok(F80_INF);
    }
    if e < -16446 {
        return Ok(0);
    }
    if e == -16446 {
        return Ok(u128::from(num.cmp_mag(&den) == std::cmp::Ordering::Greater));
    }
    let keep_bits = if e >= -16382 {
        64usize
    } else {
        (64 - (-16382 - e)) as usize
    };
    let mut sig: u64 = 0;
    for i in 0..keep_bits {
        if num.cmp_mag(&den) != std::cmp::Ordering::Less {
            sig = (sig << 1) | 1;
            num.sub_assign(&den);
        } else {
            sig <<= 1;
        }
        if i + 1 < keep_bits {
            num.shl_assign(1);
        }
    }
    num.shl_assign(1);
    let round_up = match num.cmp_mag(&den) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Equal => (sig & 1) == 1,
        std::cmp::Ordering::Less => false,
    };
    Ok(finish_f80(e, sig, round_up))
}

enum F80Val {
    Zero(u128),
    Finite { sign: u128, exp: i64, sig: u64 },
    Inf(u128),
    Nan(u128),
}

fn unpack_f80(bits: u128) -> F80Val {
    let sign = bits & F80_SIGN_BIT;
    let biased = ((bits >> 64) & 0x7FFF) as i64;
    let mut sig = bits as u64;
    if biased == 0x7FFF {
        if (sig & ((1u64 << 63) - 1)) == 0 {
            F80Val::Inf(sign)
        } else {
            F80Val::Nan(bits | (1u128 << 62))
        }
    } else if biased == 0 {
        if sig == 0 {
            F80Val::Zero(sign)
        } else {
            let lz = sig.leading_zeros() as i64;
            sig <<= lz;
            F80Val::Finite {
                sign,
                exp: -16382 - lz,
                sig,
            }
        }
    } else if sig == 0 {
        F80Val::Zero(sign)
    } else {
        let lz = sig.leading_zeros() as i64;
        sig <<= lz;
        F80Val::Finite {
            sign,
            exp: biased - 16383 - lz,
            sig,
        }
    }
}

fn shr_u64_sticky(val: u64, shift: u32, mut guard: bool, mut sticky: bool) -> (u64, bool, bool) {
    if shift == 0 {
        (val, guard, sticky)
    } else if shift > 64 {
        (0, false, sticky || guard || val != 0)
    } else if shift == 64 {
        sticky |= guard || (val & ((1u64 << 63) - 1)) != 0;
        guard = (val >> 63) != 0;
        (0, guard, sticky)
    } else {
        let mask = (1u64 << (shift - 1)) - 1;
        sticky |= guard || (val & mask) != 0;
        guard = ((val >> (shift - 1)) & 1) != 0;
        (val >> shift, guard, sticky)
    }
}

fn round_pack_f80(
    sign: u128,
    mut exp: i64,
    mut sig: u64,
    mut guard: bool,
    mut sticky: bool,
) -> u128 {
    if sig == 0 && !guard && !sticky {
        return sign;
    }
    if exp < -16382 {
        let sh = (-16382 - exp) as u64;
        let shift = sh.min(65) as u32;
        (sig, guard, sticky) = shr_u64_sticky(sig, shift, guard, sticky);
        exp = -16382;
    }
    if guard && (sticky || (sig & 1) == 1) {
        let (s2, ov) = sig.overflowing_add(1);
        if ov {
            sig = 1u64 << 63;
            exp += 1;
        } else {
            sig = s2;
        }
    }
    if sig == 0 {
        return sign;
    }
    if exp > 16383 {
        return sign | F80_INF;
    }
    if exp == -16382 && (sig >> 63) == 0 {
        sign | u128::from(sig)
    } else {
        sign | (((exp + 16383) as u128) << 64) | u128::from(sig)
    }
}

fn f80_to_ieee_bits(bits: u128, exp_bits: u32, frac_bits: u32) -> u64 {
    let bias = (1i64 << (exp_bits - 1)) - 1;
    let inf_exp = (1u64 << exp_bits) - 1;
    let sign_shift = exp_bits + frac_bits;
    match unpack_f80(bits) {
        F80Val::Zero(s) => u64::from(s != 0) << sign_shift,
        F80Val::Inf(s) => (u64::from(s != 0) << sign_shift) | (inf_exp << frac_bits),
        F80Val::Nan(n) => {
            let s = u64::from((n & F80_SIGN_BIT) != 0) << sign_shift;
            let payload = ((n as u64) >> (63 - frac_bits)) & ((1u64 << frac_bits) - 1);
            s | (inf_exp << frac_bits) | (1u64 << (frac_bits - 1)) | payload
        }
        F80Val::Finite { sign, mut exp, sig } => {
            let s = u64::from(sign != 0) << sign_shift;
            let min_exp = 1 - bias;
            let base_shift = 63 - frac_bits;
            let (mut frac, guard, sticky) = if exp < min_exp {
                let extra = (min_exp - exp) as u64;
                let total_shift = (u64::from(base_shift) + extra).min(65) as u32;
                exp = min_exp - 1;
                shr_u64_sticky(sig, total_shift, false, false)
            } else {
                shr_u64_sticky(sig, base_shift, false, false)
            };
            if guard && (sticky || (frac & 1) == 1) {
                frac += 1;
                if exp >= min_exp && frac >= (2u64 << frac_bits) {
                    frac >>= 1;
                    exp += 1;
                } else if exp < min_exp && frac == (1u64 << frac_bits) {
                    exp = min_exp;
                }
            }
            if exp > bias {
                return s | (inf_exp << frac_bits);
            }
            if exp < min_exp {
                s | (frac & ((1u64 << frac_bits) - 1))
            } else {
                let biased = (exp + bias) as u64;
                s | (biased << frac_bits) | (frac & ((1u64 << frac_bits) - 1))
            }
        }
    }
}

/// Converts `x86_fp80` bits to `f64` with single IEEE-754 round-to-nearest-even rounding.
pub fn f80_to_f64(bits: u128) -> f64 {
    f64::from_bits(f80_to_ieee_bits(bits, 11, 52))
}

/// Converts `x86_fp80` bits to `f32` with single IEEE-754 round-to-nearest-even rounding.
pub fn f80_to_f32(bits: u128) -> f32 {
    f32::from_bits(f80_to_ieee_bits(bits, 8, 23) as u32)
}

/// Adds two `x86_fp80` values with 64-bit significand and round-to-nearest-even.
pub fn f80_add(a: u128, b: u128) -> u128 {
    match (unpack_f80(a), unpack_f80(b)) {
        (F80Val::Nan(n), _) | (_, F80Val::Nan(n)) => n,
        (F80Val::Inf(sa), F80Val::Inf(sb)) => {
            if sa == sb {
                sa | F80_INF
            } else {
                F80_QNAN
            }
        }
        (F80Val::Inf(s), _) | (_, F80Val::Inf(s)) => s | F80_INF,
        (F80Val::Zero(sa), F80Val::Zero(sb)) => sa & sb,
        (F80Val::Zero(_), _) => b,
        (_, F80Val::Zero(_)) => a,
        (
            F80Val::Finite {
                sign: sa,
                exp: ea,
                sig: ma,
            },
            F80Val::Finite {
                sign: sb,
                exp: eb,
                sig: mb,
            },
        ) => {
            let ((sign_big, mut exp, sig_big), (sign_sm, exp_sm, sig_sm)) = if (ea, ma) >= (eb, mb)
            {
                ((sa, ea, ma), (sb, eb, mb))
            } else {
                ((sb, eb, mb), (sa, ea, ma))
            };
            let raw_diff = exp - exp_sm;
            let diff = raw_diff.min(65) as u32;
            let (aligned_sm, guard, sticky) = shr_u64_sticky(sig_sm, diff, false, false);
            if sign_big == sign_sm {
                let sum = u128::from(sig_big) + u128::from(aligned_sm);
                if (sum >> 64) != 0 {
                    let g = (sum & 1) != 0;
                    let st = guard || sticky;
                    round_pack_f80(sign_big, exp + 1, (sum >> 1) as u64, g, st)
                } else {
                    round_pack_f80(sign_big, exp, sum as u64, guard, sticky)
                }
            } else if diff <= 64 {
                let big = u128::from(sig_big) << 64;
                let sm = u128::from(sig_sm) << (64 - diff);
                let mut d = big - sm;
                if d == 0 {
                    return 0;
                }
                while (d >> 127) == 0 && exp > -16382 {
                    d <<= 1;
                    exp -= 1;
                }
                let hi = (d >> 64) as u64;
                let g = ((d >> 63) & 1) != 0;
                let st = (d & ((1u128 << 63) - 1)) != 0;
                round_pack_f80(sign_big, exp, hi, g, st)
            } else if sig_big == (1u64 << 63) && raw_diff == 65 && sig_sm > (1u64 << 63) {
                round_pack_f80(sign_big, exp - 1, u64::MAX, false, false)
            } else {
                round_pack_f80(sign_big, exp, sig_big, false, false)
            }
        }
    }
}

/// Returns `true` if `bits` represents any non-zero `x86_fp80` value (including subnormals/Inf/NaN).
pub fn f80_is_nonzero(bits: u128) -> bool {
    (bits & ((1u128 << 79) - 1)) != 0
}

/// Truncates an `x86_fp80` value toward zero to `i128`, returning `None` on NaN/Inf/out-of-range.
pub fn f80_to_i128(bits: u128) -> Option<i128> {
    match unpack_f80(bits) {
        F80Val::Zero(_) => Some(0),
        F80Val::Inf(_) | F80Val::Nan(_) => None,
        F80Val::Finite { sign, exp, sig } => {
            if exp < 0 {
                return Some(0);
            }
            if exp > 127 {
                return None;
            }
            let mag = if exp <= 63 {
                u128::from(sig >> (63 - exp))
            } else {
                u128::from(sig) << (exp - 63)
            };
            if sign == 0 {
                (mag <= i128::MAX as u128).then_some(mag as i128)
            } else if mag == (1u128 << 127) {
                Some(i128::MIN)
            } else if mag < (1u128 << 127) {
                Some(-(mag as i128))
            } else {
                None
            }
        }
    }
}

/// Truncates an `x86_fp80` value toward zero to `u128`, returning `None` on NaN/Inf/out-of-range.
pub fn f80_to_u128(bits: u128) -> Option<u128> {
    match unpack_f80(bits) {
        F80Val::Zero(_) => Some(0),
        F80Val::Inf(_) | F80Val::Nan(_) => None,
        F80Val::Finite { sign, exp, sig } => {
            if exp < 0 {
                return Some(0);
            }
            if sign != 0 || exp > 127 {
                return None;
            }
            Some(if exp <= 63 {
                u128::from(sig >> (63 - exp))
            } else {
                u128::from(sig) << (exp - 63)
            })
        }
    }
}

/// Subtracts two `x86_fp80` values with 64-bit significand and round-to-nearest-even.
pub fn f80_sub(a: u128, b: u128) -> u128 {
    f80_add(a, b ^ F80_SIGN_BIT)
}

/// Multiplies two `x86_fp80` values with 64-bit significand and round-to-nearest-even.
pub fn f80_mul(a: u128, b: u128) -> u128 {
    match (unpack_f80(a), unpack_f80(b)) {
        (F80Val::Nan(n), _) | (_, F80Val::Nan(n)) => n,
        (F80Val::Inf(_), F80Val::Zero(_)) | (F80Val::Zero(_), F80Val::Inf(_)) => F80_QNAN,
        (F80Val::Inf(sa), F80Val::Inf(sb)) => (sa ^ sb) | F80_INF,
        (F80Val::Inf(sa), F80Val::Finite { sign: sb, .. })
        | (F80Val::Finite { sign: sb, .. }, F80Val::Inf(sa)) => (sa ^ sb) | F80_INF,
        (F80Val::Zero(sa), F80Val::Zero(sb)) => sa ^ sb,
        (F80Val::Zero(sa), F80Val::Finite { sign: sb, .. })
        | (F80Val::Finite { sign: sb, .. }, F80Val::Zero(sa)) => sa ^ sb,
        (
            F80Val::Finite {
                sign: sa,
                exp: ea,
                sig: ma,
            },
            F80Val::Finite {
                sign: sb,
                exp: eb,
                sig: mb,
            },
        ) => {
            let sign = sa ^ sb;
            let prod = u128::from(ma) * u128::from(mb);
            if (prod >> 127) != 0 {
                let hi = (prod >> 64) as u64;
                let guard = ((prod >> 63) & 1) != 0;
                let sticky = (prod & ((1u128 << 63) - 1)) != 0;
                round_pack_f80(sign, ea + eb + 1, hi, guard, sticky)
            } else {
                let hi = (prod >> 63) as u64;
                let guard = ((prod >> 62) & 1) != 0;
                let sticky = (prod & ((1u128 << 62) - 1)) != 0;
                round_pack_f80(sign, ea + eb, hi, guard, sticky)
            }
        }
    }
}

/// Divides two `x86_fp80` values with 64-bit significand and round-to-nearest-even.
pub fn f80_div(a: u128, b: u128) -> u128 {
    match (unpack_f80(a), unpack_f80(b)) {
        (F80Val::Nan(n), _) | (_, F80Val::Nan(n)) => n,
        (F80Val::Inf(_), F80Val::Inf(_)) | (F80Val::Zero(_), F80Val::Zero(_)) => F80_QNAN,
        (F80Val::Inf(sa), F80Val::Finite { sign: sb, .. })
        | (F80Val::Inf(sa), F80Val::Zero(sb)) => (sa ^ sb) | F80_INF,
        (F80Val::Finite { sign: sa, .. }, F80Val::Inf(sb))
        | (F80Val::Zero(sa), F80Val::Inf(sb)) => sa ^ sb,
        (F80Val::Finite { sign: sa, .. }, F80Val::Zero(sb)) => (sa ^ sb) | F80_INF,
        (F80Val::Zero(sa), F80Val::Finite { sign: sb, .. }) => sa ^ sb,
        (
            F80Val::Finite {
                sign: sa,
                exp: ea,
                sig: ma,
            },
            F80Val::Finite {
                sign: sb,
                exp: eb,
                sig: mb,
            },
        ) => {
            let sign = sa ^ sb;
            let mut exp = ea - eb;
            let mut rem = u128::from(ma);
            let den = u128::from(mb);
            if rem < den {
                rem <<= 1;
                exp -= 1;
            }
            let mut sig = 0u64;
            for _ in 0..64 {
                sig <<= 1;
                if rem >= den {
                    rem -= den;
                    sig |= 1;
                }
                rem <<= 1;
            }
            let guard = if rem >= den {
                rem -= den;
                true
            } else {
                false
            };
            let sticky = rem != 0;
            round_pack_f80(sign, exp, sig, guard, sticky)
        }
    }
}

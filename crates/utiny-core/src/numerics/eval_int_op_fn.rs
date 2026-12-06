use super::*;

pub fn eval_int_op(
    width: u8,
    signed: bool,
    op: NumericIntOp,
    policy: IntOverflowPolicy,
    lhs: u64,
    rhs: u64,
) -> Result<u64, IntFault> {
    let mask = mask_for_bits(width);
    let min_signed = -(1_i128 << (width - 1));
    let max_signed = (1_i128 << (width - 1)) - 1;

    match op {
        NumericIntOp::BitAnd => Ok((lhs & rhs) & mask),
        NumericIntOp::BitOr => Ok((lhs | rhs) & mask),
        NumericIntOp::BitXor => Ok((lhs ^ rhs) & mask),
        NumericIntOp::BitNot => Ok((!lhs) & mask),
        NumericIntOp::Neg => {
            if signed {
                let l = i128::from(sign_extend(lhs, width));
                let res = -l;
                if policy == IntOverflowPolicy::C11SignedChecked
                    && (res < min_signed || res > max_signed)
                {
                    return Err(IntFault::Overflow);
                }
                Ok((res as u64) & mask)
            } else {
                Ok((0_u64.wrapping_sub(lhs & mask)) & mask)
            }
        }
        NumericIntOp::Add => {
            if signed && policy == IntOverflowPolicy::C11SignedChecked {
                let res = i128::from(sign_extend(lhs, width)) + i128::from(sign_extend(rhs, width));
                if res < min_signed || res > max_signed {
                    return Err(IntFault::Overflow);
                }
                Ok((res as u64) & mask)
            } else {
                Ok((lhs.wrapping_add(rhs)) & mask)
            }
        }
        NumericIntOp::Sub => {
            if signed && policy == IntOverflowPolicy::C11SignedChecked {
                let res = i128::from(sign_extend(lhs, width)) - i128::from(sign_extend(rhs, width));
                if res < min_signed || res > max_signed {
                    return Err(IntFault::Overflow);
                }
                Ok((res as u64) & mask)
            } else {
                Ok((lhs.wrapping_sub(rhs)) & mask)
            }
        }
        NumericIntOp::Mul => {
            if signed && policy == IntOverflowPolicy::C11SignedChecked {
                let res = i128::from(sign_extend(lhs, width)) * i128::from(sign_extend(rhs, width));
                if res < min_signed || res > max_signed {
                    return Err(IntFault::Overflow);
                }
                Ok((res as u64) & mask)
            } else {
                Ok((lhs.wrapping_mul(rhs)) & mask)
            }
        }
        NumericIntOp::Div | NumericIntOp::Rem => {
            if signed {
                let l = i128::from(sign_extend(lhs, width));
                let r = i128::from(sign_extend(rhs, width));
                if r == 0 {
                    return Err(IntFault::DivideByZero);
                }
                if l == min_signed && r == -1 {
                    if policy == IntOverflowPolicy::C11SignedChecked {
                        return Err(IntFault::Overflow);
                    }
                    return Ok(if op == NumericIntOp::Div {
                        (min_signed as u64) & mask
                    } else {
                        0
                    });
                }
                let res = if op == NumericIntOp::Div {
                    l / r
                } else {
                    l % r
                };
                Ok((res as u64) & mask)
            } else {
                let l = lhs & mask;
                let r = rhs & mask;
                if r == 0 {
                    return Err(IntFault::DivideByZero);
                }
                let res = if op == NumericIntOp::Div {
                    l / r
                } else {
                    l % r
                };
                Ok(res & mask)
            }
        }
        NumericIntOp::Shl | NumericIntOp::Shr => {
            // rhs is passed as an i64-extended shift count if signed, or u64 if unsigned.
            // Callers pass shift count as i64 in rhs (negative detected when bit 63 set in Go/C11 signed).
            // Convention: rhs is interpreted as signed i64 shift count for negative check.
            let shift_i64 = rhs as i64;
            match policy {
                IntOverflowPolicy::C11SignedChecked | IntOverflowPolicy::C11UnsignedWrap => {
                    if shift_i64 < 0 || shift_i64 >= i64::from(width) {
                        return Err(IntFault::ShiftOverflow);
                    }
                    let shift = shift_i64 as u32;
                    if op == NumericIntOp::Shl {
                        if signed && policy == IntOverflowPolicy::C11SignedChecked {
                            let l = i128::from(sign_extend(lhs, width));
                            if l < 0 {
                                return Err(IntFault::Overflow);
                            }
                            let shifted = l << shift;
                            if shifted > max_signed {
                                return Err(IntFault::Overflow);
                            }
                            Ok((shifted as u64) & mask)
                        } else {
                            Ok(((lhs & mask) << shift) & mask)
                        }
                    } else if signed {
                        Ok(((sign_extend(lhs, width) >> shift) as u64) & mask)
                    } else {
                        Ok(((lhs & mask) >> shift) & mask)
                    }
                }
                IntOverflowPolicy::GoWrapping => {
                    if shift_i64 < 0 {
                        return Err(IntFault::NegativeShift);
                    }
                    if shift_i64 >= i64::from(width) {
                        return if op == NumericIntOp::Shr && signed && sign_extend(lhs, width) < 0 {
                            Ok(mask)
                        } else {
                            Ok(0)
                        };
                    }
                    let shift = shift_i64 as u32;
                    if op == NumericIntOp::Shl {
                        Ok(((lhs & mask) << shift) & mask)
                    } else if signed {
                        Ok(((sign_extend(lhs, width) >> shift) as u64) & mask)
                    } else {
                        Ok(((lhs & mask) >> shift) & mask)
                    }
                }
            }
        }
    }
}

pub fn eval_f32_op(op: NumericFloatOp, lhs_bits: u32, rhs_bits: u32) -> u32 {
    let l = f32::from_bits(lhs_bits);
    let r = f32::from_bits(rhs_bits);
    let result = match op {
        NumericFloatOp::Add => l + r,
        NumericFloatOp::Sub => l - r,
        NumericFloatOp::Mul => l * r,
        NumericFloatOp::Div => l / r,
        NumericFloatOp::Neg => -l,
    };
    canonicalize_f32(result)
}

pub fn eval_f64_op(op: NumericFloatOp, lhs_bits: u64, rhs_bits: u64) -> u64 {
    let l = f64::from_bits(lhs_bits);
    let r = f64::from_bits(rhs_bits);
    let result = match op {
        NumericFloatOp::Add => l + r,
        NumericFloatOp::Sub => l - r,
        NumericFloatOp::Mul => l * r,
        NumericFloatOp::Div => l / r,
        NumericFloatOp::Neg => -l,
    };
    canonicalize_f64(result)
}

pub fn eval_f32_cmp(cmp: NumericCmp, lhs_bits: u32, rhs_bits: u32) -> bool {
    let l = f32::from_bits(lhs_bits);
    let r = f32::from_bits(rhs_bits);
    match cmp {
        NumericCmp::Eq => l == r,
        NumericCmp::Ne => l != r,
        NumericCmp::Lt => l < r,
        NumericCmp::Le => l <= r,
        NumericCmp::Gt => l > r,
        NumericCmp::Ge => l >= r,
    }
}

pub fn eval_f64_cmp(cmp: NumericCmp, lhs_bits: u64, rhs_bits: u64) -> bool {
    let l = f64::from_bits(lhs_bits);
    let r = f64::from_bits(rhs_bits);
    match cmp {
        NumericCmp::Eq => l == r,
        NumericCmp::Ne => l != r,
        NumericCmp::Lt => l < r,
        NumericCmp::Le => l <= r,
        NumericCmp::Gt => l > r,
        NumericCmp::Ge => l >= r,
    }
}

pub fn eval_complex64_op(op: NumericComplexOp, lhs: (u32, u32), rhs: (u32, u32)) -> (u32, u32) {
    let (a, b) = (f32::from_bits(lhs.0), f32::from_bits(lhs.1));
    let (c, d) = (f32::from_bits(rhs.0), f32::from_bits(rhs.1));
    let (re, im) = match op {
        NumericComplexOp::Add => (a + c, b + d),
        NumericComplexOp::Sub => (a - c, b - d),
        NumericComplexOp::Neg => (-a, -b),
        NumericComplexOp::Mul => ((a * c) - (b * d), (a * d) + (b * c)),
        NumericComplexOp::Div => complex_div_f32(a, b, c, d),
    };
    (canonicalize_f32(re), canonicalize_f32(im))
}

pub fn eval_complex128_op(op: NumericComplexOp, lhs: (u64, u64), rhs: (u64, u64)) -> (u64, u64) {
    let (a, b) = (f64::from_bits(lhs.0), f64::from_bits(lhs.1));
    let (c, d) = (f64::from_bits(rhs.0), f64::from_bits(rhs.1));
    let (re, im) = match op {
        NumericComplexOp::Add => (a + c, b + d),
        NumericComplexOp::Sub => (a - c, b - d),
        NumericComplexOp::Neg => (-a, -b),
        NumericComplexOp::Mul => ((a * c) - (b * d), (a * d) + (b * c)),
        NumericComplexOp::Div => complex_div_f64(a, b, c, d),
    };
    (canonicalize_f64(re), canonicalize_f64(im))
}

pub(super) fn complex_div_f32(a: f32, b: f32, c: f32, d: f32) -> (f32, f32) {
    // Smith's scaled complex division to prevent spurious intermediate overflow
    if c.abs() >= d.abs() {
        if c == 0.0 {
            return (a / c, b / c);
        }
        let r = d / c;
        let denom = c + d * r;
        ((a + b * r) / denom, (b - a * r) / denom)
    } else {
        let r = c / d;
        let denom = d + c * r;
        ((a * r + b) / denom, (b * r - a) / denom)
    }
}

pub(super) fn complex_div_f64(a: f64, b: f64, c: f64, d: f64) -> (f64, f64) {
    if c.abs() >= d.abs() {
        if c == 0.0 {
            return (a / c, b / c);
        }
        let r = d / c;
        let denom = c + d * r;
        ((a + b * r) / denom, (b - a * r) / denom)
    } else {
        let r = c / d;
        let denom = d + c * r;
        ((a * r + b) / denom, (b * r - a) / denom)
    }
}

pub fn eval_complex64_eq(lhs: (u32, u32), rhs: (u32, u32)) -> bool {
    f32::from_bits(lhs.0) == f32::from_bits(rhs.0) && f32::from_bits(lhs.1) == f32::from_bits(rhs.1)
}

pub fn eval_complex128_eq(lhs: (u64, u64), rhs: (u64, u64)) -> bool {
    f64::from_bits(lhs.0) == f64::from_bits(rhs.0) && f64::from_bits(lhs.1) == f64::from_bits(rhs.1)
}

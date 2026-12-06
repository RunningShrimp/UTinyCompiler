use super::*;

pub const DATA_MODEL_VERSION: &str = "lp64-det-v2";

pub const NUMERIC_SEMANTICS_VERSION: &str = "ieee754-det-v2";

pub const TYPE_RULES_VERSION: &str = "type-rules-v2";

pub const CANONICAL_F32_QNAN: u32 = 0x7fc0_0000;

pub const CANONICAL_F64_QNAN: u64 = 0x7ff8_0000_0000_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FloatClass {
    Finite,
    NegZero,
    PosInf,
    NegInf,
    Nan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarFloatError {
    Malformed,
    Overflow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntFault {
    DivideByZero,
    Overflow,
    ShiftOverflow,
    NegativeShift,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatToIntFault {
    OutOfRangeOrNan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumericIntOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Neg,
    BitAnd,
    BitOr,
    BitXor,
    BitNot,
    Shl,
    Shr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumericFloatOp {
    Add,
    Sub,
    Mul,
    Div,
    Neg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumericComplexOp {
    Add,
    Sub,
    Mul,
    Div,
    Neg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumericCmp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntOverflowPolicy {
    /// C11 signed arithmetic: trap on signed overflow and invalid shift count.
    C11SignedChecked,
    /// C11 unsigned arithmetic: modulo 2^N wrap, trap on shift >= width.
    C11UnsignedWrap,
    /// Go signed/unsigned arithmetic: two's-complement wrap, trap only on negative shift.
    GoWrapping,
}

pub fn canonicalize_f32(value: f32) -> u32 {
    if value.is_nan() {
        CANONICAL_F32_QNAN
    } else {
        value.to_bits()
    }
}

pub fn canonicalize_f64(value: f64) -> u64 {
    if value.is_nan() {
        CANONICAL_F64_QNAN
    } else {
        value.to_bits()
    }
}

pub fn classify_f32(bits: u32) -> FloatClass {
    let val = f32::from_bits(bits);
    if val.is_nan() {
        FloatClass::Nan
    } else if val.is_infinite() {
        if val.is_sign_negative() {
            FloatClass::NegInf
        } else {
            FloatClass::PosInf
        }
    } else if bits == 0x8000_0000 {
        FloatClass::NegZero
    } else {
        FloatClass::Finite
    }
}

pub fn classify_f64(bits: u64) -> FloatClass {
    let val = f64::from_bits(bits);
    if val.is_nan() {
        FloatClass::Nan
    } else if val.is_infinite() {
        if val.is_sign_negative() {
            FloatClass::NegInf
        } else {
            FloatClass::PosInf
        }
    } else if bits == 0x8000_0000_0000_0000 {
        FloatClass::NegZero
    } else {
        FloatClass::Finite
    }
}

pub fn mask_for_bits(bit_width: u8) -> u64 {
    match bit_width {
        8 => 0xff,
        16 => 0xffff,
        32 => 0xffff_ffff,
        64 => u64::MAX,
        _ => unreachable!("valid scalar int width"),
    }
}

pub fn sign_extend(bits: u64, bit_width: u8) -> i64 {
    match bit_width {
        8 => (bits as u8 as i8) as i64,
        16 => (bits as u16 as i16) as i64,
        32 => (bits as u32 as i32) as i64,
        64 => bits as i64,
        _ => unreachable!("valid scalar int width"),
    }
}

pub fn truncate_bits(bits: u64, bit_width: u8) -> u64 {
    bits & mask_for_bits(bit_width)
}

pub fn eval_int_cast(from_width: u8, from_signed: bool, to_width: u8, bits: u64) -> u64 {
    let extended = if from_signed {
        sign_extend(bits, from_width) as u64
    } else {
        truncate_bits(bits, from_width)
    };
    truncate_bits(extended, to_width)
}

pub fn eval_int_cmp(width: u8, signed: bool, cmp: NumericCmp, lhs: u64, rhs: u64) -> bool {
    if signed {
        let l = sign_extend(lhs, width);
        let r = sign_extend(rhs, width);
        match cmp {
            NumericCmp::Eq => l == r,
            NumericCmp::Ne => l != r,
            NumericCmp::Lt => l < r,
            NumericCmp::Le => l <= r,
            NumericCmp::Gt => l > r,
            NumericCmp::Ge => l >= r,
        }
    } else {
        let l = truncate_bits(lhs, width);
        let r = truncate_bits(rhs, width);
        match cmp {
            NumericCmp::Eq => l == r,
            NumericCmp::Ne => l != r,
            NumericCmp::Lt => l < r,
            NumericCmp::Le => l <= r,
            NumericCmp::Gt => l > r,
            NumericCmp::Ge => l >= r,
        }
    }
}

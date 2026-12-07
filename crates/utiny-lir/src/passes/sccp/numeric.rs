//! Constant folding of the individual LIR operations for SCCP. Every rule
//! mirrors the VM semantics as the test-only LIR interpreter implements it
//! (`tests/common/lir_interp.rs`), so a folded value is bit-for-bit what
//! execution would produce, and an operation that would fault stays
//! overdefined so the instruction keeps trapping.

use utiny_core::numerics::{
    IntOverflowPolicy, NumericCmp, NumericFloatOp, NumericIntOp, canonicalize_f32,
    canonicalize_f64, eval_f32_cmp, eval_f32_op, eval_f32_to_f64, eval_f64_cmp, eval_f64_op,
    eval_f64_to_f32, eval_float_to_int_c11, eval_int_cmp, eval_int_op, eval_int_to_f32,
    eval_int_to_f64,
};

use super::{Const, Lat};
use crate::{BinOpKind, CastKind, CmpOpKind, LirType, UnOpKind};

pub(super) fn binop_const(op: BinOpKind, ty: LirType, l: u64, r: u64, checked: bool) -> Lat {
    // Floating add/sub/mul never fault; division and remainder do not fold.
    if is_float(ty) {
        return match op {
            BinOpKind::Add | BinOpKind::Sub | BinOpKind::Mul => {
                Lat::Const(Const::Float(ty, float_op(op, ty, l, r)))
            }
            _ => Lat::Over,
        };
    }
    if ty == LirType::Bool {
        let (a, b) = (l & 1, r & 1);
        return match op {
            BinOpKind::And => Lat::Const(Const::Bool(a & b != 0)),
            BinOpKind::Or => Lat::Const(Const::Bool(a | b != 0)),
            BinOpKind::Xor => Lat::Const(Const::Bool(a ^ b != 0)),
            _ => Lat::Over,
        };
    }
    let kind = match op {
        BinOpKind::Add => NumericIntOp::Add,
        BinOpKind::Sub => NumericIntOp::Sub,
        BinOpKind::Mul => NumericIntOp::Mul,
        BinOpKind::And => NumericIntOp::BitAnd,
        BinOpKind::Or => NumericIntOp::BitOr,
        BinOpKind::Xor => NumericIntOp::BitXor,
        // Div/Rem would fault on a zero divisor, Shl/Shr on a bad shift count:
        // never folded, the instruction keeps trapping at run time.
        BinOpKind::Div | BinOpKind::Rem | BinOpKind::Shl | BinOpKind::Shr => return Lat::Over,
    };
    match eval_int_op(
        bits_of(ty) as u8,
        is_signed(ty),
        kind,
        overflow_policy(ty, checked),
        l,
        r,
    ) {
        Ok(bits) => Lat::Const(int_const(ty, bits)),
        Err(_) => Lat::Over,
    }
}

pub(super) fn unop_const(op: UnOpKind, ty: LirType, s: u64, checked: bool) -> Lat {
    if is_float(ty) {
        return match op {
            UnOpKind::Neg => {
                let bits = if ty == LirType::F32 {
                    u64::from(eval_f32_op(NumericFloatOp::Neg, s as u32, 0))
                } else {
                    eval_f64_op(NumericFloatOp::Neg, s, 0)
                };
                Lat::Const(Const::Float(ty, bits))
            }
            UnOpKind::Not => Lat::Over,
        };
    }
    if ty == LirType::Bool {
        return match op {
            UnOpKind::Not => Lat::Const(Const::Bool(mask(ty, s) == 0)),
            UnOpKind::Neg => Lat::Over,
        };
    }
    let kind = match op {
        UnOpKind::Neg => NumericIntOp::Neg,
        UnOpKind::Not => NumericIntOp::BitNot,
    };
    match eval_int_op(
        bits_of(ty) as u8,
        is_signed(ty),
        kind,
        overflow_policy(ty, checked),
        s,
        0,
    ) {
        Ok(bits) => Lat::Const(int_const(ty, bits)),
        Err(_) => Lat::Over,
    }
}

pub(super) fn cmp_const(op: CmpOpKind, ty: LirType, l: u64, r: u64) -> Lat {
    let cmp = numeric_cmp(op);
    let result = if ty == LirType::Bool {
        let (a, b) = (l & 1, r & 1);
        match cmp {
            NumericCmp::Eq => a == b,
            NumericCmp::Ne => a != b,
            NumericCmp::Lt => a < b,
            NumericCmp::Le => a <= b,
            NumericCmp::Gt => a > b,
            NumericCmp::Ge => a >= b,
        }
    } else if ty == LirType::F32 {
        eval_f32_cmp(cmp, l as u32, r as u32)
    } else if ty == LirType::F64 {
        eval_f64_cmp(cmp, l, r)
    } else {
        // Pointers compare as unsigned 64-bit, exactly like the interpreter.
        eval_int_cmp(bits_of(ty) as u8, is_signed(ty), cmp, l, r)
    };
    Lat::Const(Const::Bool(result))
}

pub(super) fn cast_const(kind: CastKind, from: LirType, to: LirType, s: u64) -> Lat {
    match kind {
        CastKind::Trunc | CastKind::Bitcast => Lat::Const(int_const(to, mask(to, s))),
        CastKind::Sext => Lat::Const(int_const(to, mask(to, sext(from, s) as u64))),
        CastKind::Zext => Lat::Const(int_const(to, mask(to, mask(from, s)))),
        // Both conversions are the VM's own (`numerics`): an integer reaches
        // f32 with ONE rounding, which a detour through f64 would break for
        // integers above 2^53.
        CastKind::IntToFloat => {
            let (width, signed) = (bits_of(from) as u8, is_signed(from));
            if to == LirType::F32 {
                Lat::Const(Const::Float(
                    to,
                    u64::from(eval_int_to_f32(width, signed, s)),
                ))
            } else {
                Lat::Const(Const::Float(to, eval_int_to_f64(width, signed, s)))
            }
        }
        CastKind::FloatToFloat => {
            let bits = if from == LirType::F32 {
                eval_f32_to_f64(s as u32)
            } else {
                u64::from(eval_f64_to_f32(s))
            };
            Lat::Const(Const::Float(to, bits))
        }
        CastKind::FloatToInt => {
            // The VM range-checks the truncated value; out-of-range or
            // non-finite values stay overdefined so the cast keeps trapping.
            let v = if from == LirType::F32 {
                f64::from(f32::from_bits(s as u32))
            } else {
                f64::from_bits(s)
            };
            let Some((width, signed)) = int_width_signed(to) else {
                return Lat::Over;
            };
            match eval_float_to_int_c11(v, width, signed) {
                Ok(bits) => Lat::Const(int_const(to, bits)),
                Err(_) => Lat::Over,
            }
        }
    }
}

fn float_op(op: BinOpKind, ty: LirType, l: u64, r: u64) -> u64 {
    if ty == LirType::F32 {
        let (a, b) = (f32::from_bits(l as u32), f32::from_bits(r as u32));
        let v = match op {
            BinOpKind::Add => a + b,
            BinOpKind::Sub => a - b,
            BinOpKind::Mul => a * b,
            _ => f32::NAN,
        };
        u64::from(canonicalize_f32(v))
    } else {
        let (a, b) = (f64::from_bits(l), f64::from_bits(r));
        let v = match op {
            BinOpKind::Add => a + b,
            BinOpKind::Sub => a - b,
            BinOpKind::Mul => a * b,
            _ => f64::NAN,
        };
        canonicalize_f64(v)
    }
}

/// An integer-typed constant; `Bool` results become boolean constants.
pub(super) fn int_const(ty: LirType, bits: u64) -> Const {
    if ty == LirType::Bool {
        Const::Bool(bits != 0)
    } else {
        Const::Int(ty, bits)
    }
}

fn numeric_cmp(op: CmpOpKind) -> NumericCmp {
    match op {
        CmpOpKind::Eq => NumericCmp::Eq,
        CmpOpKind::Ne => NumericCmp::Ne,
        CmpOpKind::Lt => NumericCmp::Lt,
        CmpOpKind::Le => NumericCmp::Le,
        CmpOpKind::Gt => NumericCmp::Gt,
        CmpOpKind::Ge => NumericCmp::Ge,
    }
}

/// The VM derives the overflow policy from the operand type and the checked
/// flag, exactly like `InstructionV2::IntOpAt`.
fn overflow_policy(ty: LirType, checked: bool) -> IntOverflowPolicy {
    if !is_signed(ty) {
        IntOverflowPolicy::C11UnsignedWrap
    } else if checked {
        IntOverflowPolicy::C11SignedChecked
    } else {
        IntOverflowPolicy::GoWrapping
    }
}

fn int_width_signed(ty: LirType) -> Option<(u8, bool)> {
    match ty {
        LirType::I8 => Some((8, true)),
        LirType::U8 => Some((8, false)),
        LirType::I16 => Some((16, true)),
        LirType::U16 => Some((16, false)),
        LirType::I32 => Some((32, true)),
        LirType::U32 => Some((32, false)),
        LirType::I64 => Some((64, true)),
        LirType::U64 => Some((64, false)),
        _ => None,
    }
}

fn bits_of(ty: LirType) -> u32 {
    match ty {
        LirType::Bool => 1,
        LirType::I8 | LirType::U8 => 8,
        LirType::I16 | LirType::U16 => 16,
        LirType::I32 | LirType::U32 | LirType::F32 => 32,
        LirType::I64 | LirType::U64 | LirType::F64 | LirType::Ptr | LirType::Dyn => 64,
        LirType::Slice => 64,
    }
}

fn is_signed(ty: LirType) -> bool {
    matches!(ty, LirType::I8 | LirType::I16 | LirType::I32 | LirType::I64)
}

fn is_float(ty: LirType) -> bool {
    matches!(ty, LirType::F32 | LirType::F64)
}

fn mask(ty: LirType, v: u64) -> u64 {
    let b = bits_of(ty);
    if b >= 64 { v } else { v & ((1u64 << b) - 1) }
}

fn sext(ty: LirType, v: u64) -> i64 {
    let b = bits_of(ty);
    let v = mask(ty, v);
    if b >= 64 {
        v as i64
    } else {
        let shift = 64 - b;
        ((v << shift) as i64) >> shift
    }
}

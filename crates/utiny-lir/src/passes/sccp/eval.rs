//! SCCP instruction evaluation: picks the lattice value of one instruction
//! from its operands' lattice values and hands the actual arithmetic to the
//! VM-exact folding in [`super::numeric`].

use super::numeric;
use super::{Analysis, Const, Lat};
use crate::{LirInst, LirType, Reg};

/// One operand: not yet known, untrackable, or a known bit pattern of the
/// expected type.
enum Operand {
    Unknown,
    Over,
    Val(u64),
}

/// The operand pair of a two-operand instruction.
enum Operands {
    Unknown,
    Over,
    Both(u64, u64),
}

/// The lattice value one instruction produces from the current state.
pub(super) fn inst_value(analysis: &Analysis, inst: &LirInst) -> Lat {
    match inst {
        LirInst::ConstInt { ty, bits, .. } => Lat::Const(numeric::int_const(*ty, mask(*ty, *bits))),
        LirInst::CellAddr { .. } => Lat::Over,
        LirInst::ConstBool { value, .. } => Lat::Const(Const::Bool(*value)),
        LirInst::ConstFloat { ty, bits, .. } => Lat::Const(Const::Float(*ty, mask(*ty, *bits))),
        LirInst::BinOp {
            op,
            ty,
            lhs,
            rhs,
            checked,
            ..
        } => fold2(analysis, *lhs, *rhs, *ty, |l, r| {
            numeric::binop_const(*op, *ty, l, r, *checked)
        }),
        LirInst::UnOp {
            op,
            ty,
            src,
            checked,
            ..
        } => fold1(analysis, *src, *ty, |s| {
            numeric::unop_const(*op, *ty, s, *checked)
        }),
        LirInst::Cmp {
            op, ty, lhs, rhs, ..
        } => fold2(analysis, *lhs, *rhs, *ty, |l, r| {
            numeric::cmp_const(*op, *ty, l, r)
        }),
        LirInst::Cast {
            kind,
            from,
            to,
            src,
            ..
        } => fold1(analysis, *src, *from, |s| {
            numeric::cast_const(*kind, *from, *to, s)
        }),
        // Memory, calls and pointer arithmetic are never trackable, phis are
        // merged over executable edges by the propagation itself, and a dynamic
        // literal has no scalar bit pattern to fold.
        LirInst::Alloca { .. }
        | LirInst::Load { .. }
        | LirInst::Store { .. }
        | LirInst::Call { .. }
        | LirInst::CallIndirect { .. }
        | LirInst::MakeClosure { .. }
        | LirInst::Gep { .. }
        | LirInst::PtrDiff { .. }
        | LirInst::Phi { .. }
        | LirInst::ConstDyn { .. }
        | LirInst::ConstFunc { .. }
        | LirInst::DynBox { .. }
        | LirInst::DynUnbox { .. }
        | LirInst::DynUnary { .. }
        | LirInst::DynBinary { .. }
        | LirInst::DynContainer { .. }
        | LirInst::Slice { .. }
        | LirInst::Str { .. }
        | LirInst::Map { .. }
        | LirInst::Interface { .. }
        | LirInst::Chan { .. }
        | LirInst::Spawn { .. }
        | LirInst::Select { .. }
        | LirInst::DeferPush { .. }
        | LirInst::DeferRun
        // W13-A: the va_list builtins mutate the varargs cursor; never fold them.
        | LirInst::MarkVariadic
        | LirInst::VaStart { .. }
        | LirInst::VaEnd { .. }
        | LirInst::VaCopy { .. }
        | LirInst::VaArg { .. }
        | LirInst::FrameAddr { .. }
        | LirInst::ReturnAddr { .. }
        // Inline assembly is an opaque hardware effect; never fold it.
        | LirInst::Asm { .. }
        | LirInst::Exception { .. } => Lat::Over,
    }
}

/// The value of a one-operand instruction: an unknown operand stays unknown
/// and an untrackable one stays over, otherwise the operand bits are folded.
fn fold1(analysis: &Analysis, src: Reg, want: LirType, fold: impl FnOnce(u64) -> Lat) -> Lat {
    match operand(analysis, src, want) {
        Operand::Unknown => Lat::Unknown,
        Operand::Over => Lat::Over,
        Operand::Val(s) => fold(s),
    }
}

/// `fold1` for an instruction with two operands.
fn fold2(
    analysis: &Analysis,
    lhs: Reg,
    rhs: Reg,
    want: LirType,
    fold: impl FnOnce(u64, u64) -> Lat,
) -> Lat {
    match operands(analysis, lhs, rhs, want) {
        Operands::Unknown => Lat::Unknown,
        Operands::Over => Lat::Over,
        Operands::Both(l, r) => fold(l, r),
    }
}

/// The constant instruction that replaces one whose lattice value is
/// `Const(c)`: same destination, so dominance is untouched.
pub(super) fn const_inst(dst: Reg, c: Const) -> LirInst {
    match c {
        Const::Int(ty, bits) => LirInst::ConstInt { dst, ty, bits },
        Const::Bool(value) => LirInst::ConstBool { dst, value },
        Const::Float(ty, bits) => LirInst::ConstFloat { dst, ty, bits },
    }
}

fn operand(analysis: &Analysis, reg: Reg, want: LirType) -> Operand {
    match analysis.get(reg) {
        Lat::Unknown => Operand::Unknown,
        Lat::Over => Operand::Over,
        Lat::Const(c) => match c.typed_bits(want) {
            Some(bits) => Operand::Val(bits),
            // A constant of a different type would be invalid IR; do not fold.
            None => Operand::Over,
        },
    }
}

fn operands(analysis: &Analysis, lhs: Reg, rhs: Reg, want: LirType) -> Operands {
    match (operand(analysis, lhs, want), operand(analysis, rhs, want)) {
        (Operand::Unknown, _) | (_, Operand::Unknown) => Operands::Unknown,
        (Operand::Over, _) | (_, Operand::Over) => Operands::Over,
        (Operand::Val(l), Operand::Val(r)) => Operands::Both(l, r),
    }
}

fn mask(ty: LirType, v: u64) -> u64 {
    // Widest types need no mask; narrower ones keep their low bits.
    if matches!(
        ty,
        LirType::I64 | LirType::U64 | LirType::F64 | LirType::Ptr
    ) {
        v
    } else if ty == LirType::Bool {
        v & 1
    } else {
        v & ((1u64 << 32) - 1)
    }
}

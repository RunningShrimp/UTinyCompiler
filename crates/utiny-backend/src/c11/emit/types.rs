//! LIR scalar type mapping for the `c11-emit` backend.
//!
//! `Bool` is a 1-bit value stored in one byte here (`tests/common/lir_interp.rs`),
//! which the C `_Bool` type reproduces exactly as long as only 0/1 is ever
//! stored; the interpreter masks bools with `& 1`, so narrowing *to* `Bool` is
//! emitted as a `& 1` test rather than a plain `!= 0` conversion.

use utiny_lir::{BinOpKind, CmpOpKind, LirInst, LirType, Reg};

/// The C type spelled for declarations of `ty` (note the trailing `*` on Ptr).
pub fn c_type(ty: LirType) -> &'static str {
    match ty {
        LirType::Bool => "bool",
        LirType::I8 => "int8_t",
        LirType::I16 => "int16_t",
        LirType::I32 => "int32_t",
        LirType::I64 => "int64_t",
        LirType::U8 => "uint8_t",
        LirType::U16 => "uint16_t",
        LirType::U32 => "uint32_t",
        LirType::U64 => "uint64_t",
        LirType::F32 => "float",
        LirType::F64 => "double",
        LirType::Ptr => "void *",
        // Opaque 8-byte handles; c11-emit never materializes one.
        LirType::Dyn | LirType::Slice => "uint64_t",
    }
}

pub fn is_signed(ty: LirType) -> bool {
    matches!(ty, LirType::I8 | LirType::I16 | LirType::I32 | LirType::I64)
}

pub fn is_float(ty: LirType) -> bool {
    matches!(ty, LirType::F32 | LirType::F64)
}

pub fn bits_of(ty: LirType) -> u8 {
    match ty {
        LirType::Bool => 1,
        LirType::I8 | LirType::U8 => 8,
        LirType::I16 | LirType::U16 => 16,
        LirType::I32 | LirType::U32 | LirType::F32 => 32,
        LirType::I64
        | LirType::U64
        | LirType::F64
        | LirType::Ptr
        | LirType::Dyn
        | LirType::Slice => 64,
    }
}

/// Masks a raw constant to `ty` the way the interpreter does (`mask`).
pub fn mask_bits(ty: LirType, bits: u64) -> u64 {
    let b = u32::from(bits_of(ty));
    if b >= 64 {
        bits
    } else {
        bits & ((1u64 << b) - 1)
    }
}

/// Sign-extends a masked value to i64 the way the interpreter does (`sext`).
pub fn sext_bits(ty: LirType, bits: u64) -> i64 {
    let masked = mask_bits(ty, bits);
    let b = u32::from(bits_of(ty));
    if b >= 64 {
        masked as i64
    } else {
        let shift = 64 - b;
        ((masked << shift) as i64) >> shift
    }
}

/// The C spelling of the most negative value of signed `ty`.
pub fn min_signed_expr(ty: LirType) -> &'static str {
    match ty {
        LirType::I8 => "(int8_t)-128",
        LirType::I16 => "(int16_t)-32768",
        LirType::I32 => "(int32_t)(-2147483647 - 1)",
        LirType::I64 => "(int64_t)(-9223372036854775807LL - 1)",
        _ => "0",
    }
}

/// The C spelling of the most positive value of signed `ty`.
pub fn max_signed_expr(ty: LirType) -> &'static str {
    match ty {
        LirType::I8 => "(int8_t)127",
        LirType::I16 => "(int16_t)32767",
        LirType::I32 => "(int32_t)2147483647",
        LirType::I64 => "(int64_t)9223372036854775807LL",
        _ => "0",
    }
}

/// The initializer a register variable starts with ("zero" for every type).
pub fn zero_init(ty: LirType) -> &'static str {
    match ty {
        LirType::Bool => "false",
        LirType::Ptr => "NULL",
        _ => "0",
    }
}

/// The operator kind of a binary instruction, if the backend lowers it.
pub fn bin_op_text(op: BinOpKind) -> Option<&'static str> {
    match op {
        BinOpKind::Add => Some("+"),
        BinOpKind::Sub => Some("-"),
        BinOpKind::Mul => Some("*"),
        BinOpKind::Div => Some("/"),
        BinOpKind::Rem => Some("%"),
        BinOpKind::And => Some("&"),
        BinOpKind::Or => Some("|"),
        BinOpKind::Xor => Some("^"),
        BinOpKind::Shl | BinOpKind::Shr => None,
    }
}

pub fn cmp_op_text(op: CmpOpKind) -> &'static str {
    match op {
        CmpOpKind::Eq => "==",
        CmpOpKind::Ne => "!=",
        CmpOpKind::Lt => "<",
        CmpOpKind::Le => "<=",
        CmpOpKind::Gt => ">",
        CmpOpKind::Ge => ">=",
    }
}

/// The register an instruction defines (mirrors `LirInst::def`, which is
/// private to `utiny-lir`, so the emitter keeps its own copy).
pub fn inst_def(inst: &LirInst) -> Option<Reg> {
    match inst {
        LirInst::ConstInt { dst, .. }
        | LirInst::ConstBool { dst, .. }
        | LirInst::ConstFloat { dst, .. }
        | LirInst::ConstDyn { dst, .. }
        | LirInst::ConstFunc { dst, .. }
        | LirInst::MakeClosure { dst, .. }
        | LirInst::Alloca { dst, .. }
        | LirInst::CellAddr { dst, .. }
        | LirInst::BinOp { dst, .. }
        | LirInst::UnOp { dst, .. }
        | LirInst::Cmp { dst, .. }
        | LirInst::Cast { dst, .. }
        | LirInst::Gep { dst, .. }
        | LirInst::PtrDiff { dst, .. }
        | LirInst::Load { dst, .. }
        | LirInst::Phi { dst, .. }
        | LirInst::DynBox { dst, .. }
        | LirInst::DynUnbox { dst, .. }
        | LirInst::DynUnary { dst, .. }
        | LirInst::DynBinary { dst, .. }
        | LirInst::Select { dst, .. }
        | LirInst::VaArg { dst, .. }
        | LirInst::FrameAddr { dst, .. }
        | LirInst::ReturnAddr { dst, .. } => Some(*dst),
        LirInst::Call { dst, .. } | LirInst::CallIndirect { dst, .. } => *dst,
        LirInst::DynContainer { dst, .. }
        | LirInst::Slice { dst, .. }
        | LirInst::Map { dst, .. }
        | LirInst::Interface { dst, .. }
        | LirInst::Chan { dst, .. }
        | LirInst::Exception { dst, .. } => dst.as_ref().copied(),
        LirInst::Str { dst, .. } => Some(*dst),
        LirInst::Store { .. }
        | LirInst::Asm { .. }
        | LirInst::Spawn { .. }
        | LirInst::DeferPush { .. }
        | LirInst::DeferRun
        | LirInst::MarkVariadic
        | LirInst::VaStart { .. }
        | LirInst::VaEnd { .. }
        | LirInst::VaCopy { .. } => None,
    }
}

/// W13-A: whether the function carries the variadic definition marker, so the
/// emitted declaration, prototype and definition end in `, ...`.
pub fn is_variadic_fn(f: &utiny_lir::LirFunction) -> bool {
    f.blocks
        .iter()
        .flat_map(|b| b.insts.iter())
        .any(|i| matches!(i, LirInst::MarkVariadic))
}

/// The declared scalar type of the value an instruction defines. `None` means
/// the LIR left the register untyped (a `Call` without `ty`), which the
/// emitter refuses instead of guessing.
pub fn inst_def_ty(inst: &LirInst) -> Option<LirType> {
    match inst {
        LirInst::ConstInt { ty, .. } | LirInst::ConstFloat { ty, .. } => Some(*ty),
        LirInst::ConstBool { .. } => Some(LirType::Bool),
        LirInst::ConstDyn { .. } => Some(LirType::Dyn),
        LirInst::ConstFunc { .. } | LirInst::MakeClosure { .. } => Some(LirType::Ptr),
        LirInst::Alloca { .. } | LirInst::Gep { .. } | LirInst::CellAddr { .. } => {
            Some(LirType::Ptr)
        }
        LirInst::BinOp { ty, .. }
        | LirInst::UnOp { ty, .. }
        | LirInst::Load { ty, .. }
        | LirInst::PtrDiff { ty, .. } => Some(*ty),
        LirInst::Cast { to, .. } => Some(*to),
        LirInst::Cmp { .. } => Some(LirType::Bool),
        LirInst::DynBox { .. } => Some(LirType::Dyn),
        LirInst::DynUnbox { to, .. } => Some(*to),
        LirInst::DynUnary { op, .. } => Some(op.result_ty()),
        LirInst::DynBinary { op, .. } => Some(op.result_ty()),
        LirInst::DynContainer { op, .. } => op.result_ty(),
        LirInst::Slice { op, .. } => op.result_ty(),
        LirInst::Str { op, .. } => Some(op.result_ty()),
        LirInst::Map { op, .. } => op.result_ty(),
        LirInst::Interface { op, .. } => op.result_ty(),
        LirInst::Chan { op, .. } => op.result_ty(),
        LirInst::Exception { op, .. } => op.result_ty(),
        LirInst::Select { .. } => Some(LirType::I64),
        LirInst::Call { ty, .. } | LirInst::CallIndirect { ty, .. } => *ty,
        LirInst::Phi { ty, .. } => Some(*ty),
        LirInst::VaArg { ty, .. } => Some(*ty),
        LirInst::FrameAddr { .. } | LirInst::ReturnAddr { .. } => Some(LirType::Ptr),
        LirInst::Store { .. }
        | LirInst::Asm { .. }
        | LirInst::Spawn { .. }
        | LirInst::DeferPush { .. }
        | LirInst::DeferRun
        | LirInst::MarkVariadic
        | LirInst::VaStart { .. }
        | LirInst::VaEnd { .. }
        | LirInst::VaCopy { .. } => None,
    }
}

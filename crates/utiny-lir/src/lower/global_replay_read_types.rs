//! r18-c94/c95: provenance lattice and type/constant probes for the narrow
//! entry read-only simulator (`global_replay_read_fn` / `global_replay_sim`);
//! split out so every crate file stays within the 300-line budget.

use super::*;

/// Stack value provenance tracked by the narrow entry simulator.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Val {
    /// Scalar/constant value with no mutable-cell address provenance.
    Clean,
    /// Known integer constant value (used for index/offset bounds checks).
    Const(i128),
    /// A safe cell's storage pointer from `GlobalCell` (index into Sim cells).
    CellPtr(usize),
    /// A pointer-element array value loaded out of a safe array cell.
    PtrArray(usize),
    /// A scalar-element array value loaded out of a safe cell.
    ScalarArray(usize),
    /// A pointer value loaded out of a safe cell with this many valid bytes.
    ElemPtr(u64),
    /// `ElemPtr` advanced by a clean non-negative constant offset.
    ElemPtrArith(u64),
}

impl Val {
    pub(super) fn is_scalar(self) -> bool {
        matches!(self, Val::Clean | Val::Const(_))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ElemKind {
    Scalar,
    Pointer,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CellLoadKind {
    Pointer,
    PtrArray,
    ScalarArray,
}

fn is_pointer(table: &TypeTable, ty: TypeId) -> bool {
    matches!(
        table.get(table.unwrap_named(ty)),
        Some(TypeKind::Pointer { .. })
    )
}

fn is_scalar(table: &TypeTable, ty: TypeId) -> bool {
    matches!(
        table.get(table.unwrap_named(ty)),
        Some(TypeKind::Unit)
            | Some(TypeKind::Bool)
            | Some(TypeKind::Int { .. })
            | Some(TypeKind::Float { .. })
            | Some(TypeKind::Complex { .. })
            | Some(TypeKind::Enum { .. })
    )
}

/// Classify what `LoadPtrAt` reads through a safe cell pointer. Reading a
/// scalar directly from the cell is never accepted.
pub(super) fn cell_load_kind(table: &TypeTable, ptr_ty: TypeId) -> Option<CellLoadKind> {
    let Some(TypeKind::Pointer { target, .. }) = table.get(table.unwrap_named(ptr_ty)) else {
        return None;
    };
    match table.get(table.unwrap_named(*target))? {
        TypeKind::Pointer { .. } => Some(CellLoadKind::Pointer),
        TypeKind::Array { elem, .. } if is_pointer(table, *elem) => Some(CellLoadKind::PtrArray),
        TypeKind::Array { elem, .. } if is_scalar(table, *elem) => Some(CellLoadKind::ScalarArray),
        _ => None,
    }
}

pub(super) fn array_elem_kind(table: &TypeTable, ty: TypeId) -> Option<ElemKind> {
    let Some(TypeKind::Array { elem, .. }) = table.get(table.unwrap_named(ty)) else {
        return None;
    };
    if is_pointer(table, *elem) {
        Some(ElemKind::Pointer)
    } else if is_scalar(table, *elem) {
        Some(ElemKind::Scalar)
    } else {
        None
    }
}

pub(super) fn target_scalar(table: &TypeTable, ptr_ty: TypeId) -> bool {
    match table.get(table.unwrap_named(ptr_ty)) {
        Some(TypeKind::Pointer { target, .. }) => is_scalar(table, *target),
        _ => false,
    }
}

/// Interpret a `ConstInt` bit pattern in its typed width/signedness.
pub(super) fn int_const(table: &TypeTable, ty: TypeId, bits: u64) -> Option<i128> {
    let TypeKind::Int { width, signed } = table.get(table.unwrap_named(ty))? else {
        return None;
    };
    let w = u32::from(width.bits());
    let raw = u128::from(bits) & ((1u128 << w) - 1);
    if *signed && w > 0 && raw & (1u128 << (w - 1)) != 0 {
        Some(raw as i128 - (1i128 << w))
    } else {
        Some(raw as i128)
    }
}

/// Convert a constant through an integer cast to `ty`, or `None` when `ty` is
/// not an integer type.
pub(super) fn cast_const(table: &TypeTable, ty: TypeId, value: i128) -> Option<i128> {
    let TypeKind::Int { width, signed } = table.get(table.unwrap_named(ty))? else {
        return None;
    };
    let w = u32::from(width.bits());
    let modulus = 1i128 << w;
    let mut out = value.rem_euclid(modulus);
    if *signed {
        let sign = 1i128 << (w - 1);
        if out >= sign {
            out -= modulus;
        }
    }
    Some(out)
}

/// Fold a constant integer operation; overflow/zero-divisor falls back to an
/// unknown scalar (which conservatively rejects index use).
pub(super) fn fold_int_op(op: IntOp, values: &[i128]) -> Option<i128> {
    match (op, values) {
        (IntOp::Neg, [a]) => a.checked_neg(),
        (IntOp::BitNot, [a]) => Some(!a),
        (IntOp::Add, [a, b]) => a.checked_add(*b),
        (IntOp::Sub, [a, b]) => a.checked_sub(*b),
        (IntOp::Mul, [a, b]) => a.checked_mul(*b),
        (IntOp::Div, [a, b]) if *b != 0 => a.checked_div(*b),
        (IntOp::Rem, [a, b]) if *b != 0 => a.checked_rem(*b),
        (IntOp::BitAnd, [a, b]) => Some(a & b),
        (IntOp::BitOr, [a, b]) => Some(a | b),
        (IntOp::BitXor, [a, b]) => Some(a ^ b),
        (IntOp::Shl, [a, b]) => u32::try_from(*b)
            .ok()
            .filter(|s| *s < 128)
            .and_then(|s| a.checked_shl(s)),
        (IntOp::Shr, [a, b]) => u32::try_from(*b)
            .ok()
            .filter(|s| *s < 128)
            .and_then(|s| a.checked_shr(s)),
        _ => None,
    }
}

/// A valid array index / pointer offset: a known, non-negative constant that
/// fits in `u64`.
pub(super) fn const_index(value: Val) -> Option<u64> {
    match value {
        Val::Const(n) if n >= 0 && n <= u64::MAX as i128 => Some(n as u64),
        _ => None,
    }
}

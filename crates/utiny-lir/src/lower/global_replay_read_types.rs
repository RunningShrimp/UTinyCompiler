//! r18-c94: provenance lattice and type probes for the narrow entry read-only
//! simulator (`global_replay_read_fn`); split out so both crate files stay
//! within the 300-line budget.

use super::*;

/// Stack value provenance tracked by the narrow entry simulator.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Val {
    /// Scalar/constant value with no mutable-cell address provenance.
    Clean,
    /// A safe literal mutable cell's storage pointer from `GlobalCell`.
    CellPtr,
    /// A pointer value loaded out of a safe cell (for example a literal
    /// data pointer or an array element pointer).
    ElemPtr,
    /// `ElemPtr` advanced by a clean `PtrAddAt` offset.
    ElemPtrArith,
    /// A pointer-element array value loaded out of a safe cell.
    PtrArray,
    /// A scalar-element array value loaded out of a safe cell.
    ScalarArray,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ElemKind {
    Scalar,
    Pointer,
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

/// Classify what `LoadPtrAt` reads through a safe cell pointer. A pointer
/// value becomes `ElemPtr`; a pointer/scalar array becomes an array value.
/// Reading a scalar directly from the cell (for example pointer bits cast to a
/// narrower scalar cell) is never accepted.
pub(super) fn cell_load_kind(table: &TypeTable, ptr_ty: TypeId) -> Option<Val> {
    let Some(TypeKind::Pointer { target, .. }) = table.get(table.unwrap_named(ptr_ty)) else {
        return None;
    };
    match table.get(table.unwrap_named(*target))? {
        TypeKind::Pointer { .. } => Some(Val::ElemPtr),
        TypeKind::Array { elem, .. } if is_pointer(table, *elem) => Some(Val::PtrArray),
        TypeKind::Array { elem, .. } if is_scalar(table, *elem) => Some(Val::ScalarArray),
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

//! ABI-CC-02: the integer extension attributes of the `utiny.abi.v1` C ABI.
//!
//! clang marks every `i8`/`i16` value crossing a function boundary with
//! `signext` (signed) or `zeroext` (unsigned), and `i1` with `zeroext`, on
//! definitions, declarations and call sites alike (`SPEC-ABI-001` draft.2,
//! section 5).

use super::*;

/// The extension attribute clang attaches to `ty` at a function boundary.
pub(super) fn ext_attr(table: &TypeTable, ty: TypeId) -> Option<&'static str> {
    match table.get(table.unwrap_named(ty))? {
        TypeKind::Bool => Some("zeroext"),
        TypeKind::Int {
            width: IntWidth::I8 | IntWidth::I16,
            signed,
        } => Some(if *signed { "signext" } else { "zeroext" }),
        TypeKind::Enum { underlying, .. } => ext_attr(table, *underlying),
        _ => None,
    }
}

/// `lowered` with its extension attribute inserted after the type.
pub(super) fn typed(table: &TypeTable, ty: TypeId, lowered: &str) -> String {
    match ext_attr(table, ty) {
        Some(attr) => format!("{lowered} {attr}"),
        None => lowered.to_owned(),
    }
}

/// The return type of a signature with its attribute prefixed: define,
/// declare and call spell return attributes before the type.
pub(super) fn ret_decl(table: &TypeTable, results: &[TypeId], lowered: &str) -> String {
    match results {
        [one] => match ext_attr(table, *one) {
            Some(attr) => format!("{attr} {lowered}"),
            None => lowered.to_owned(),
        },
        _ => lowered.to_owned(),
    }
}

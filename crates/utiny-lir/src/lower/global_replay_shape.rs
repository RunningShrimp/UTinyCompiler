//! r18-c95: literal bounds for safe mutable replay cells, collected from the
//! safe initializer group's `MakeArray` instructions in initialization order.

use super::*;

/// Shape of a safe literal cell's C object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SafeKind {
    /// A pointer cell such as `static const char *p = "abc";`.
    Pointer,
    /// A pointer-array cell such as `static const char *t[2] = {"abcd","e"};`.
    PointerArray,
    /// A pointer-to-scalar-array cell.
    ScalarArray,
}

#[derive(Clone, Debug)]
pub(super) struct SafeShape {
    pub(super) kind: SafeKind,
    /// Length of the single string literal (including its NUL), pointer cells.
    pub(super) literal_len: u64,
    /// Element count of the cell's own array value.
    pub(super) array_len: u64,
    /// Per-element literal lengths (including NUL), pointer-array cells.
    pub(super) elem_lens: Vec<u64>,
}

fn make_arrays(group: &[InstructionV2]) -> Vec<(TypeId, u64)> {
    group
        .iter()
        .filter_map(|inst| match inst {
            InstructionV2::MakeArray { ty, len } => Some((*ty, *len)),
            _ => None,
        })
        .collect()
}

/// Derive the bounded literal shape of a safe initializer group, or `None`
/// when the group does not fit one of the supported pointer/array shapes.
pub(super) fn safe_shape(
    group: &[InstructionV2],
    cell_ptr_ty: TypeId,
    table: &TypeTable,
) -> Option<SafeShape> {
    let target = match table.get(table.unwrap_named(cell_ptr_ty))? {
        TypeKind::Pointer { target, .. } => table.unwrap_named(*target),
        _ => return None,
    };
    let arrays = make_arrays(group);
    match table.get(target)? {
        TypeKind::Pointer { .. } => {
            if arrays.len() != 1 {
                return None;
            }
            let literal_len = arrays[0].1;
            if literal_len == 0 {
                return None;
            }
            Some(SafeShape {
                kind: SafeKind::Pointer,
                literal_len,
                array_len: 0,
                elem_lens: Vec::new(),
            })
        }
        TypeKind::Array { elem, len } => {
            let elem_is_ptr = matches!(
                table.get(table.unwrap_named(*elem)),
                Some(TypeKind::Pointer { .. })
            );
            let mut own = None;
            let mut elem_lens = Vec::new();
            for &(ty, alen) in &arrays {
                if table.unwrap_named(ty) == target {
                    if own.is_some() {
                        return None;
                    }
                    own = Some(alen);
                } else {
                    elem_lens.push(alen);
                }
            }
            if own? != *len || *len == 0 {
                return None;
            }
            if elem_is_ptr {
                if elem_lens.len() as u64 != *len || elem_lens.contains(&0) {
                    return None;
                }
                Some(SafeShape {
                    kind: SafeKind::PointerArray,
                    literal_len: 0,
                    array_len: *len,
                    elem_lens,
                })
            } else {
                if !elem_lens.is_empty() {
                    return None;
                }
                Some(SafeShape {
                    kind: SafeKind::ScalarArray,
                    literal_len: *len,
                    array_len: *len,
                    elem_lens,
                })
            }
        }
        _ => None,
    }
}

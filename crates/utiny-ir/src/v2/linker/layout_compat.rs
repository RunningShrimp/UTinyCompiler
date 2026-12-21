use super::*;

/// ABI-BOUND-02: by-value aggregates require per-field equality of
/// (offset, size, align, scalar class) in addition to any layout digest.
///
/// This predicate isolates the case where two signatures differ because of
/// aggregate *layout* so the linker can report E-ABI-LAYOUT-MISMATCH instead of
/// a generic signature mismatch. A struct with the same nominal name whose
/// fields were added, removed or reordered (size/align/offset change) is a
/// layout mismatch; a field whose scalar class changed (i32 -> i64) is not,
/// and stays a signature mismatch (ABI-VER-06).
pub(super) fn layout_only_mismatch(table: &TypeTable, a: TypeId, b: TypeId) -> bool {
    if a == b {
        return false;
    }
    match (table.get(a), table.get(b)) {
        (
            Some(TypeKind::Struct {
                nominal_id: n1,
                fields: f1,
                size: s1,
                align: a1,
                has_flex_array: fl1,
                flex_member: fx1,
            }),
            Some(TypeKind::Struct {
                nominal_id: n2,
                fields: f2,
                size: s2,
                align: a2,
                has_flex_array: fl2,
                flex_member: fx2,
            }),
        ) => {
            n1.name == n2.name
                && fl1 == fl2
                && fx1 == fx2
                && common_fields_compatible(table, f1, f2)
                && (s1 != s2 || a1 != a2 || f1.len() != f2.len() || field_offsets_differ(f1, f2))
        }
        (
            Some(TypeKind::Union {
                nominal_id: n1,
                fields: f1,
                size: s1,
                align: a1,
            }),
            Some(TypeKind::Union {
                nominal_id: n2,
                fields: f2,
                size: s2,
                align: a2,
            }),
        ) => {
            n1.name == n2.name
                && union_fields_compatible(table, f1, f2)
                && (s1 != s2 || a1 != a2 || f1.len() != f2.len())
        }
        _ => false,
    }
}

/// Reordering fields changes the byte offset of the fields that keep their
/// name, even when the multiset of offsets is unchanged; compare by name.
fn field_offsets_differ(f1: &[StructFieldDef], f2: &[StructFieldDef]) -> bool {
    f1.iter()
        .any(|x| match f2.iter().find(|y| y.name == x.name) {
            Some(y) => x.byte_offset != y.byte_offset,
            None => false,
        })
}

/// Fields present under the same name on both sides must keep their scalar
/// class and bitfield shape; added or reordered fields are covered by the
/// caller's size/align/offset comparison.
fn common_fields_compatible(
    table: &TypeTable,
    f1: &[StructFieldDef],
    f2: &[StructFieldDef],
) -> bool {
    f1.iter()
        .all(|x| match f2.iter().find(|y| y.name == x.name) {
            Some(y) => {
                x.bitfield == y.bitfield
                    && (x.ty == y.ty
                        || layout_only_mismatch(table, x.ty, y.ty)
                        || both_pointers(table, x.ty, y.ty))
            }
            None => true,
        })
}

/// Unions keep a single scalar class per field name; the payload bytes are
/// covered by the size/align comparison.
fn union_fields_compatible(table: &TypeTable, f1: &[UnionFieldDef], f2: &[UnionFieldDef]) -> bool {
    f1.iter()
        .all(|x| match f2.iter().find(|y| y.name == x.name) {
            Some(y) => {
                x.ty == y.ty
                    || layout_only_mismatch(table, x.ty, y.ty)
                    || both_pointers(table, x.ty, y.ty)
            }
            None => true,
        })
}

/// Pointer identity is not a layout property: two modules may each declare
/// their own version of a self-referential node type, and the pointer field
/// still occupies one machine word on both sides.
fn both_pointers(table: &TypeTable, a: TypeId, b: TypeId) -> bool {
    matches!(table.get(a), Some(TypeKind::Pointer { .. }))
        && matches!(table.get(b), Some(TypeKind::Pointer { .. }))
}

/// BOUND-02 applies to every by-value aggregate in the signature; if at least
/// one parameter or result pair differs only by layout, the signature check
/// reports a layout mismatch rather than a type mismatch.
pub(super) fn signature_layout_only_mismatch(
    table: &TypeTable,
    imp_params: &[TypeId],
    exp_params: &[TypeId],
    imp_results: &[TypeId],
    exp_results: &[TypeId],
) -> bool {
    imp_params.len() == exp_params.len()
        && imp_results.len() == exp_results.len()
        && imp_params
            .iter()
            .zip(exp_params)
            .chain(imp_results.iter().zip(exp_results))
            .all(|(&a, &b)| a == b || layout_only_mismatch(table, a, b))
        && imp_params
            .iter()
            .zip(exp_params)
            .chain(imp_results.iter().zip(exp_results))
            .any(|(&a, &b)| a != b)
}

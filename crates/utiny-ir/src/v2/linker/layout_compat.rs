use super::*;

/// ABI-BOUND-02: by-value aggregates require per-field equality of
/// (offset, size, align, scalar class) in addition to any layout digest.
///
/// This predicate isolates the case where two signatures differ *only* in
/// aggregate layout so the linker can report E-ABI-LAYOUT-MISMATCH instead of
/// a generic signature mismatch: the nominal name, field names, field order and
/// field scalar classes are equal, while size, align or byte offsets differ.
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
            }),
            Some(TypeKind::Struct {
                nominal_id: n2,
                fields: f2,
                size: s2,
                align: a2,
                has_flex_array: fl2,
            }),
        ) => {
            n1.name == n2.name
                && fl1 == fl2
                && fields_match(table, f1, f2)
                && (s1 != s2
                    || a1 != a2
                    || f1
                        .iter()
                        .zip(f2.iter())
                        .any(|(x, y)| x.byte_offset != y.byte_offset))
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
                && f1.len() == f2.len()
                && f1.iter().zip(f2.iter()).all(|(x, y)| {
                    x.name == y.name && (x.ty == y.ty || layout_only_mismatch(table, x.ty, y.ty))
                })
                && (s1 != s2 || a1 != a2)
        }
        _ => false,
    }
}

fn fields_match(table: &TypeTable, f1: &[StructFieldDef], f2: &[StructFieldDef]) -> bool {
    f1.len() == f2.len()
        && f1.iter().zip(f2.iter()).all(|(x, y)| {
            x.name == y.name
                && x.bitfield == y.bitfield
                && (x.ty == y.ty || layout_only_mismatch(table, x.ty, y.ty))
        })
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

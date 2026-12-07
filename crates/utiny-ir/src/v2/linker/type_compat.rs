use super::*;

/// ABI-BOUND-01: when linking an import to an export, only a pointer's
/// `const`/`mut` qualification may differ between the two declarations. The
/// pointee and every other qualifier must still match exactly.
pub(super) fn pointer_qualifier_compat(table: &TypeTable, a: TypeId, b: TypeId) -> bool {
    if a == b {
        return true;
    }
    match (table.get(a), table.get(b)) {
        (
            Some(TypeKind::Pointer {
                target: t1,
                qualifiers: q1,
                allow_arithmetic: c1,
            }),
            Some(TypeKind::Pointer {
                target: t2,
                qualifiers: q2,
                allow_arithmetic: c2,
            }),
        ) => {
            t1 == t2
                && c1 == c2
                && q1.is_volatile == q2.is_volatile
                && q1.is_restrict == q2.is_restrict
                && q1.is_atomic == q2.is_atomic
        }
        _ => false,
    }
}

/// Checks ISO C11 §6.2.7p1 cross-TU pointer compatibility:
/// 1. Opaque forward-declared struct/union pointer (`Pointer { target: Unit }`) matches
///    concrete `Pointer { target: Struct | Union }`.
/// 2. Anonymous `typedef struct { ... }` / `typedef union { ... }` (`__anon_struct_*` /
///    `__anon_union_*`) with identical member names, offsets, size, align, and compatible field types.
pub(super) fn opaque_link_type_compat(table: &TypeTable, a: TypeId, b: TypeId) -> bool {
    if a == b {
        return true;
    }
    match (table.get(a), table.get(b)) {
        (
            Some(TypeKind::Pointer {
                target: t1,
                qualifiers: q1,
                ..
            }),
            Some(TypeKind::Pointer {
                target: t2,
                qualifiers: q2,
                ..
            }),
        ) if q1.is_const == q2.is_const => {
            let k1 = table.get(*t1);
            let k2 = table.get(*t2);
            if (matches!(k1, Some(TypeKind::Unit))
                && matches!(k2, Some(TypeKind::Struct { .. } | TypeKind::Union { .. })))
                || (matches!(k2, Some(TypeKind::Unit))
                    && matches!(k1, Some(TypeKind::Struct { .. } | TypeKind::Union { .. })))
            {
                return true;
            }
            anon_aggregate_layout_compat(table, *t1, *t2)
        }
        _ => false,
    }
}

pub(super) fn anon_aggregate_layout_compat(table: &TypeTable, a: TypeId, b: TypeId) -> bool {
    if a == b {
        return true;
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
        ) if n1.name.starts_with("__anon_struct_")
            && n2.name.starts_with("__anon_struct_")
            && s1 == s2
            && a1 == a2
            && fl1 == fl2
            && f1.len() == f2.len() =>
        {
            f1.iter().zip(f2.iter()).all(|(x, y)| {
                x.name == y.name
                    && x.byte_offset == y.byte_offset
                    && x.bitfield == y.bitfield
                    && (x.ty == y.ty
                        || opaque_link_type_compat(table, x.ty, y.ty)
                        || anon_aggregate_layout_compat(table, x.ty, y.ty))
            })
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
        ) if n1.name.starts_with("__anon_union_")
            && n2.name.starts_with("__anon_union_")
            && s1 == s2
            && a1 == a2
            && f1.len() == f2.len() =>
        {
            f1.iter().zip(f2.iter()).all(|(x, y)| {
                x.name == y.name
                    && (x.ty == y.ty
                        || opaque_link_type_compat(table, x.ty, y.ty)
                        || anon_aggregate_layout_compat(table, x.ty, y.ty))
            })
        }
        _ => false,
    }
}

use super::flex_compat::flex_member_layout_compat;
use super::merge::remap_type_id;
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
/// 1. Opaque forward-declared struct/union pointer (`Pointer { target: Unit }`
///    before W9M-3, or the empty nominal record placeholder W9M-3 interns for
///    a tag the TU declares but does not define: no field, size 0) matches a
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
            if (is_opaque_target(k1) && is_record(k2)) || (is_opaque_target(k2) && is_record(k1)) {
                return true;
            }
            anon_aggregate_layout_compat(table, *t1, *t2)
        }
        _ => false,
    }
}

/// The opaque pointer targets: `Unit`, or the empty nominal record
/// placeholder of a tag this TU does not define (no field, size 0; the
/// frontend lays out no field-less record, so the mark is unambiguous).
fn is_opaque_target(k: Option<&TypeKind>) -> bool {
    match k {
        Some(TypeKind::Unit) => true,
        Some(TypeKind::Struct { fields, size, .. }) => fields.is_empty() && *size == 0,
        Some(TypeKind::Union { fields, size, .. }) => fields.is_empty() && *size == 0,
        _ => false,
    }
}

fn is_record(k: Option<&TypeKind>) -> bool {
    matches!(k, Some(TypeKind::Struct { .. } | TypeKind::Union { .. }))
}

/// ABI-VER-03: a candidate struct entry only unifies when every field keeps
/// its name, offset, bitfield width and scalar class. Incoming field types
/// resolve through the linker's remap; pointer fields may differ only by
/// qualifiers (ABI-BOUND-01). A collision leaves both entries distinct so the
/// import check reports E-LINK-SIGNATURE-MISMATCH.
pub(super) fn struct_fields_unify(
    fields: &[StructFieldDef],
    candidate: &TypeKind,
    local: &TypeTable,
    global: &mut TypeTable,
    memo: &mut [Option<TypeId>],
) -> bool {
    let TypeKind::Struct { fields: ef, .. } = candidate else {
        return false;
    };
    let ef = ef.clone();
    fields.len() == ef.len()
        && fields.iter().zip(&ef).all(|(lf, gf)| {
            lf.name == gf.name
                && lf.byte_offset == gf.byte_offset
                && lf.bitfield == gf.bitfield
                && {
                    let mapped = remap_type_id(lf.ty, local, global, memo);
                    mapped == gf.ty || pointer_qualifier_compat(global, mapped, gf.ty)
                }
        })
}

/// Remaps a union with the same candidate-binding rule as structs: normalize
/// the nominal digest, bind `memo` before descending so self-referential
/// fields resolve, and unify with an identical global union when its fields
/// keep name and type.
pub(super) fn remap_union_type(
    id: TypeId,
    kind: TypeKind,
    local: &TypeTable,
    global: &mut TypeTable,
    memo: &mut [Option<TypeId>],
) -> TypeId {
    let TypeKind::Union {
        mut nominal_id,
        fields,
        size,
        align,
    } = kind
    else {
        unreachable!("remap_union_type requires a union kind")
    };
    nominal_id.file.clear();
    let layout_key: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
    nominal_id.def_digest = utiny_core::source::digest_bytes(
        format!(
            "{}:{}:{size}:{align}:{layout_key:?}",
            nominal_id.profile, nominal_id.name
        )
        .as_bytes(),
    );
    if let Some(existing_idx) = global.entries().iter().position(|e| {
        matches!(
            e,
            TypeKind::Union { nominal_id: nid, size: s, align: a, fields: ef }
                if *nid == nominal_id && *s == size && *a == align && ef.len() == fields.len()
        )
    }) {
        let gid = TypeId(existing_idx as u32);
        memo[id.0 as usize] = Some(gid);
        let candidate = global.entries()[existing_idx].clone();
        if union_fields_unify(&fields, &candidate, local, global, memo) {
            return gid;
        }
        memo[id.0 as usize] = None;
    }
    let gid = global.push_raw(TypeKind::Unit);
    memo[id.0 as usize] = Some(gid);
    let fields = fields
        .into_iter()
        .map(|f| UnionFieldDef {
            ty: remap_type_id(f.ty, local, global, memo),
            ..f
        })
        .collect();
    global.set_entry(
        gid,
        TypeKind::Union {
            nominal_id,
            fields,
            size,
            align,
        },
    );
    gid
}

fn union_fields_unify(
    fields: &[UnionFieldDef],
    candidate: &TypeKind,
    local: &TypeTable,
    global: &mut TypeTable,
    memo: &mut [Option<TypeId>],
) -> bool {
    let TypeKind::Union { fields: ef, .. } = candidate else {
        return false;
    };
    let ef = ef.clone();
    fields.len() == ef.len()
        && fields.iter().zip(&ef).all(|(lf, gf)| {
            lf.name == gf.name && {
                let mapped = remap_type_id(lf.ty, local, global, memo);
                mapped == gf.ty || pointer_qualifier_compat(global, mapped, gf.ty)
            }
        })
}

/// ABI-VER-03: same reasoning for tagged enums: every variant must keep its
/// name, tag and payload scalar classes, or both entries stay distinct and
/// aggregate fields referencing them compare unequal at the import check.
pub(super) fn tagged_variants_unify(
    variants: &[TaggedVariantDef],
    candidate: &TypeKind,
    local: &TypeTable,
    global: &mut TypeTable,
    memo: &mut [Option<TypeId>],
) -> bool {
    let TypeKind::TaggedEnum { variants: ev, .. } = candidate else {
        return false;
    };
    let ev = ev.clone();
    variants.len() == ev.len()
        && variants.iter().zip(&ev).all(|(lv, gv)| {
            lv.name == gv.name
                && lv.tag == gv.tag
                && lv.payload.len() == gv.payload.len()
                && lv
                    .payload
                    .iter()
                    .zip(&gv.payload)
                    .all(|(&lp, &gp)| remap_type_id(lp, local, global, memo) == gp)
        })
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
        ) if n1.name.starts_with("__anon_struct_")
            && n2.name.starts_with("__anon_struct_")
            && s1 == s2
            && a1 == a2
            && fl1 == fl2
            && flex_member_layout_compat(table, fx1, fx2)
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

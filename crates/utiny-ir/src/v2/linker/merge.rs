use super::flex_compat::flex_members_unify;
use super::type_compat::{remap_union_type, struct_fields_unify, tagged_variants_unify};
use super::*;
use crate::v2::types::StructFlexMember;

fn flex_meta_matches(a: &Option<StructFlexMember>, b: &Option<StructFlexMember>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            x.name == y.name && x.byte_offset == y.byte_offset && x.align == y.align
        }
        _ => false,
    }
}

pub(super) fn merge_type_table(local: &TypeTable, global: &mut TypeTable) -> Vec<TypeId> {
    let n = local.len();
    let mut memo: Vec<Option<TypeId>> = vec![None; n];
    // Fixed v2 scalar/string prefix 0..=14 maps 1-to-1
    for (i, slot) in memo.iter_mut().enumerate().take(15.min(n)) {
        *slot = Some(TypeId(i as u32));
    }
    for i in 0..n {
        remap_type_id(TypeId(i as u32), local, global, &mut memo);
    }
    memo.into_iter().map(|id| id.expect("remapped")).collect()
}

pub(super) fn remap_type_id(
    id: TypeId,
    local: &TypeTable,
    global: &mut TypeTable,
    memo: &mut [Option<TypeId>],
) -> TypeId {
    if let Some(mapped) = memo[id.0 as usize] {
        return mapped;
    }
    let kind = local.get(id).expect("verified local type").clone();
    let mapped_kind = match kind {
        TypeKind::Unit
        | TypeKind::Bool
        | TypeKind::Int { .. }
        | TypeKind::Float { .. }
        | TypeKind::Complex { .. }
        | TypeKind::String => kind,
        TypeKind::Array { elem, len } => TypeKind::Array {
            elem: remap_type_id(elem, local, global, memo),
            len,
        },
        TypeKind::Slice { elem } => TypeKind::Slice {
            elem: remap_type_id(elem, local, global, memo),
        },
        TypeKind::Pointer {
            target,
            qualifiers,
            allow_arithmetic,
        } => TypeKind::Pointer {
            target: remap_type_id(target, local, global, memo),
            qualifiers,
            allow_arithmetic,
        },
        TypeKind::Func {
            params,
            results,
            is_closure,
        } => TypeKind::Func {
            params: params
                .into_iter()
                .map(|t| remap_type_id(t, local, global, memo))
                .collect(),
            results: results
                .into_iter()
                .map(|t| remap_type_id(t, local, global, memo))
                .collect(),
            is_closure,
        },
        TypeKind::Map { key, value } => TypeKind::Map {
            key: remap_type_id(key, local, global, memo),
            value: remap_type_id(value, local, global, memo),
        },
        TypeKind::Chan { elem, dir } => TypeKind::Chan {
            elem: remap_type_id(elem, local, global, memo),
            dir,
        },
        TypeKind::Struct {
            mut nominal_id,
            fields,
            size,
            align,
            has_flex_array,
            flex_member,
        } => {
            // Normalize file and local-TypeId-dependent def_digest so identical C header structs
            // across separate translation units unify to a single canonical global TypeId!
            nominal_id.file.clear();
            let layout_key: Vec<(&str, u64)> = fields
                .iter()
                .map(|f| (f.name.as_str(), f.byte_offset))
                .collect();
            let flex_key = flex_member
                .as_ref()
                .map(|f| (f.name.as_str(), f.byte_offset, f.align));
            nominal_id.def_digest = utiny_core::source::digest_bytes(
                format!(
                    "{}:{}:{size}:{align}:{has_flex_array}:{layout_key:?}:{flex_key:?}",
                    nominal_id.profile, nominal_id.name
                )
                .as_bytes(),
            );
            if let Some(existing_idx) = global.entries().iter().position(|e| {
                matches!(
                    e,
                    TypeKind::Struct {
                        nominal_id: nid,
                        size: s,
                        align: a,
                        has_flex_array: hf,
                        fields: ef,
                        flex_member: efx,
                    } if *nid == nominal_id
                        && *s == size
                        && *a == align
                        && *hf == has_flex_array
                        && ef.len() == fields.len()
                        && flex_meta_matches(&flex_member, efx)
                )
            }) {
                let gid = TypeId(existing_idx as u32);
                // ABI-VER-03: bind the local id before comparing so
                // self-referential fields resolve to the candidate; a
                // scalar-class or field-shape collision leaves a distinct
                // entry for the import check to report.
                memo[id.0 as usize] = Some(gid);
                let candidate = global.entries()[existing_idx].clone();
                if struct_fields_unify(&fields, &candidate, local, global, memo)
                    && flex_members_unify(&flex_member, &candidate, local, global, memo)
                {
                    return gid;
                }
                memo[id.0 as usize] = None;
            }
            let gid = global.push_raw(TypeKind::Unit);
            memo[id.0 as usize] = Some(gid);
            let fields = fields
                .into_iter()
                .map(|f| StructFieldDef {
                    ty: remap_type_id(f.ty, local, global, memo),
                    ..f
                })
                .collect();
            let flex_member = flex_member.map(|f| StructFlexMember {
                elem: remap_type_id(f.elem, local, global, memo),
                ..f
            });
            global.set_entry(
                gid,
                TypeKind::Struct {
                    nominal_id,
                    fields,
                    size,
                    align,
                    has_flex_array,
                    flex_member,
                },
            );
            return gid;
        }
        kind @ TypeKind::Union { .. } => {
            return remap_union_type(id, kind, local, global, memo);
        }
        TypeKind::Enum {
            mut nominal_id,
            underlying,
            variants,
        } => {
            nominal_id.file.clear();
            TypeKind::Enum {
                nominal_id,
                underlying: remap_type_id(underlying, local, global, memo),
                variants,
            }
        }
        TypeKind::Interface {
            nominal_id,
            methods,
        } => TypeKind::Interface {
            nominal_id,
            methods: methods
                .into_iter()
                .map(|m| InterfaceMethodSig {
                    name: m.name,
                    params: m
                        .params
                        .into_iter()
                        .map(|t| remap_type_id(t, local, global, memo))
                        .collect(),
                    results: m
                        .results
                        .into_iter()
                        .map(|t| remap_type_id(t, local, global, memo))
                        .collect(),
                })
                .collect(),
        },
        TypeKind::Named {
            mut nominal_id,
            underlying,
        } => {
            nominal_id.file.clear();
            TypeKind::Named {
                nominal_id,
                underlying: remap_type_id(underlying, local, global, memo),
            }
        }
        TypeKind::TaggedEnum {
            mut nominal_id,
            variants,
        } => {
            nominal_id.file.clear();
            let variant_key: Vec<(&str, u32, usize)> = variants
                .iter()
                .map(|v| (v.name.as_str(), v.tag, v.payload.len()))
                .collect();
            nominal_id.def_digest = utiny_core::source::digest_bytes(
                format!("{}:{}:{variant_key:?}", nominal_id.profile, nominal_id.name).as_bytes(),
            );
            if let Some(existing_idx) = global.entries().iter().position(|e| {
                matches!(
                    e,
                    TypeKind::TaggedEnum {
                        nominal_id: nid,
                        variants: ev,
                    } if *nid == nominal_id && ev.len() == variants.len()
                )
            }) {
                let gid = TypeId(existing_idx as u32);
                // ABI-VER-03: bind before comparing; a payload scalar-class
                // collision keeps both enums distinct so aggregate fields
                // referencing them compare unequal at the import check.
                memo[id.0 as usize] = Some(gid);
                let candidate = global.entries()[existing_idx].clone();
                if tagged_variants_unify(&variants, &candidate, local, global, memo) {
                    return gid;
                }
                memo[id.0 as usize] = None;
            }
            let gid = global.push_raw(TypeKind::Unit);
            memo[id.0 as usize] = Some(gid);
            let mapped_variants = variants
                .into_iter()
                .map(|v| TaggedVariantDef {
                    name: v.name,
                    tag: v.tag,
                    payload: v
                        .payload
                        .into_iter()
                        .map(|t| remap_type_id(t, local, global, memo))
                        .collect(),
                })
                .collect();
            global.set_entry(
                gid,
                TypeKind::TaggedEnum {
                    nominal_id,
                    variants: mapped_variants,
                },
            );
            return gid;
        }
        TypeKind::DynValue => TypeKind::DynValue,
        TypeKind::Rc { elem } => TypeKind::Rc {
            elem: remap_type_id(elem, local, global, memo),
        },
        TypeKind::RefCell { elem } => TypeKind::RefCell {
            elem: remap_type_id(elem, local, global, memo),
        },
    };
    let gid = global.intern(mapped_kind);
    memo[id.0 as usize] = Some(gid);
    gid
}

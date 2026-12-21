//! Flexible-array metadata compatibility helpers shared by the linker's
//! struct unification and anonymous-record layout checks (r18-c51).

use super::merge::remap_type_id;
use super::type_compat::{
    anon_aggregate_layout_compat, opaque_link_type_compat, pointer_qualifier_compat,
};
use super::*;
use crate::v2::types::StructFlexMember;

/// Flexible array metadata of two anon records matches when both are absent
/// or name/offset/alignment agree and the element types are compatible.
pub(super) fn flex_member_layout_compat(
    table: &TypeTable,
    a: &Option<StructFlexMember>,
    b: &Option<StructFlexMember>,
) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            x.name == y.name
                && x.byte_offset == y.byte_offset
                && x.align == y.align
                && (x.elem == y.elem
                    || opaque_link_type_compat(table, x.elem, y.elem)
                    || anon_aggregate_layout_compat(table, x.elem, y.elem))
        }
        _ => false,
    }
}

/// A candidate struct's flexible array element type must unify through the
/// linker remap together with the fixed fields.
pub(super) fn flex_members_unify(
    local_flex: &Option<StructFlexMember>,
    candidate: &TypeKind,
    local: &TypeTable,
    global: &mut TypeTable,
    memo: &mut [Option<TypeId>],
) -> bool {
    let TypeKind::Struct {
        flex_member: gf, ..
    } = candidate
    else {
        return false;
    };
    match (local_flex, gf) {
        (None, None) => true,
        (Some(lf), Some(gf))
            if lf.name == gf.name && lf.byte_offset == gf.byte_offset && lf.align == gf.align =>
        {
            let mapped = remap_type_id(lf.elem, local, global, memo);
            mapped == gf.elem || pointer_qualifier_compat(global, mapped, gf.elem)
        }
        _ => false,
    }
}

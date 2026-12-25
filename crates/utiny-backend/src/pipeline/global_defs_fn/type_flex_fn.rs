//! r18-c52: C rendering helpers for flexible array members and packed
//! structs, driven by the IR type metadata only (no source or TU names).

use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::types::{StructFieldDef, StructFlexMember, TypeTable};

use super::c_render_fn::c_decl;

/// `<elem_decl> <name>[]`, with the requested member alignment kept when the
/// IR records one (`__attribute__((aligned(N)))` is accepted by clang/gcc
/// under `-std=c11` and makes the aggregate alignment match the IR layout).
pub(super) fn flex_member_decl(
    table: &TypeTable,
    flex: &StructFlexMember,
) -> DiagnosticResult<String> {
    let declarator = format!("{}[]", flex.name);
    let mut decl = c_decl(table, flex.elem, &declarator)?;
    if flex.align > 1 {
        decl.push_str(&format!(" __attribute__((aligned({})))", flex.align));
    }
    Ok(decl)
}

/// A struct whose IR alignment is smaller than the natural alignment of its
/// fixed fields (or which places a field at a non-naturally-aligned offset)
/// was `__attribute__((packed))` in the source; spell that attribute so the
/// emitted C object keeps the same layout and alignment.
pub(super) fn is_packed(table: &TypeTable, fields: &[StructFieldDef], align: u64) -> bool {
    let mut natural_align = 1u64;
    let mut unaligned = false;
    for f in fields {
        let field_align = table.align_of(f.ty).unwrap_or(1).max(1);
        natural_align = natural_align.max(field_align);
        if f.bitfield.is_none() && field_align > 1 && f.byte_offset % field_align != 0 {
            unaligned = true;
        }
    }
    align < natural_align || unaligned
}

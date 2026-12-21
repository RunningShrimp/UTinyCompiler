//! The IR placeholder of an incomplete record (C11 6.7.2.3): the tag is
//! declared in this TU, its body is not. W9M-3 (2026-12-19): the placeholder
//! used to be `TypeKind::Unit`, so a pointer to such a record had no type to
//! spell — `extern struct mnt_idmap nop_mnt_idmap;` reported `unknown local`
//! and the entry-less C text could not name the object. The placeholder is
//! now an empty nominal record (no field, size 0, alignment 1 — the layout
//! `Unit` had): the tag reaches the backends, and "no field and size 0"
//! marks the record as incomplete there. The frontend lays out no field-less
//! record (`struct E {};` is `E-TYPE-INCOMPLETE`), so the mark is unambiguous.

use super::*;

/// Pushes the placeholder of a struct whose body this TU has not seen.
/// `register_struct` overwrites the entry in place once the body arrives.
pub(super) fn opaque_struct(tag_name: &str, file: &str, env: &mut C11TypeEnv) -> TypeId {
    env.table.push_raw(TypeKind::Struct {
        nominal_id: NominalId {
            profile: C11_PROFILE.to_owned(),
            file: file.to_owned(),
            name: tag_name.to_owned(),
            def_digest: "__incomplete__".to_owned(),
        },
        fields: Vec::new(),
        size: 0,
        align: 1,
        has_flex_array: false,
        flex_member: None,
    })
}

/// Pushes the placeholder of an incomplete union. A union definition interns
/// its own type instead of overwriting the placeholder, so a pointer
/// interned before the body keeps the placeholder: still the right tag, and
/// still only a forward declaration.
pub(super) fn opaque_union(tag_name: &str, file: &str, env: &mut C11TypeEnv) -> TypeId {
    env.table.push_raw(TypeKind::Union {
        nominal_id: NominalId {
            profile: C11_PROFILE.to_owned(),
            file: file.to_owned(),
            name: tag_name.to_owned(),
            def_digest: "__incomplete__".to_owned(),
        },
        fields: Vec::new(),
        size: 0,
        align: 1,
    })
}

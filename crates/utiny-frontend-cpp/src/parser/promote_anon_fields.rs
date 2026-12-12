//! Anonymous class/union member promotion (C++ [class.union.anon]).

use super::super::ast::{ClassMember, Item};

pub(super) fn promote_anon_fields(members: &[ClassMember], out: &mut Vec<ClassMember>) {
    for m in members {
        match m {
            ClassMember::Field { decl, access } => out.push(ClassMember::Field {
                decl: decl.clone(),
                access: *access,
            }),
            ClassMember::NestedItem { item, access } => {
                if let Item::Class(inner) = &**item {
                    if inner.name.starts_with("__anon") {
                        promote_anon_fields(&inner.members, out);
                    }
                }
                let _ = access;
            }
            _ => {}
        }
    }
}

use super::*;

impl C11TypeEnv {
    /// Looks up a declared local's type across the mirror scope stack,
    /// innermost first (C11 block scoping). Returns the innermost shadowing
    /// declaration's type.
    pub(crate) fn local_type(&self, name: &str) -> Option<C11Type> {
        self.local_type_scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).cloned())
    }

    /// Folds a compile-time `offsetof(type, member)` to its byte offset by
    /// resolving the member path (with anonymous-member promotion) and summing
    /// each step's layout offset from the interned IR `TypeTable`, so
    /// anonymous nesting and union steps match the VM/native layout exactly.
    /// Union steps contribute 0. Bitfield members are rejected (ISO C
    /// constraint; matches the FieldPtr path).
    pub(crate) fn offsetof_fold(&self, ty: &C11Type, member: &str) -> Option<u64> {
        let (is_union, agg_id) = match ty {
            C11Type::Struct(sid) => (false, *sid),
            C11Type::Union(uid) => (true, *uid),
            _ => return None,
        };
        let path = self.resolve_member_path(is_union, agg_id, member)?;
        let mut offset = 0u64;
        for (step_union, step_aid, field_idx, _field_ty) in path {
            if step_union {
                let def = self.unions.get(step_aid)?;
                self.table.get(def.ir_id)?;
                continue; // every union member starts at byte 0
            }
            let def = self.structs.get(step_aid)?;
            let c11_field = def.fields.get(field_idx)?;
            if c11_field.bitfield.is_some() {
                return None;
            }
            let ir_id = def.ir_id;
            match self.table.get(ir_id) {
                Some(TypeKind::Struct { fields, .. }) => {
                    offset += fields.get(field_idx).map(|f| f.byte_offset)?;
                }
                _ => return None,
            }
        }
        Some(offset)
    }
}

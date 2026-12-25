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

    /// Collects every resolution path for `field_name` starting from a
    /// `struct` or `union`: the direct member plus every name injected by
    /// anonymous struct/union members, recursively (C11 6.7.2.1p15). Each
    /// step is `(is_union, aggregate_id, field_idx, field_ty)`;
    /// `paths.len() > 1` marks the C11 6.7.2.1p17 duplicate-injected-name
    /// violation, which callers must not silently collapse to the first
    /// match.
    pub(crate) fn collect_member_paths(
        &self,
        is_union: bool,
        agg_id: usize,
        field_name: &str,
        paths: &mut Vec<Vec<(bool, usize, usize, C11Type)>>,
    ) {
        if !is_union {
            let def = &self.structs[agg_id];
            for (idx, f) in def.fields.iter().enumerate() {
                if f.is_anonymous {
                    let mut sub = Vec::new();
                    match &f.ty {
                        C11Type::Struct(sub_id) => {
                            self.collect_member_paths(false, *sub_id, field_name, &mut sub);
                        }
                        C11Type::Union(sub_id) => {
                            self.collect_member_paths(true, *sub_id, field_name, &mut sub);
                        }
                        _ => {}
                    }
                    for mut rest in sub {
                        let mut path = Vec::with_capacity(1 + rest.len());
                        path.push((false, agg_id, idx, f.ty.clone()));
                        path.append(&mut rest);
                        paths.push(path);
                    }
                } else if f.name == field_name {
                    paths.push(vec![(false, agg_id, idx, f.ty.clone())]);
                }
            }
        } else {
            let def = &self.unions[agg_id];
            for (idx, (name, ty)) in def.fields.iter().enumerate() {
                if def.anon_flags.get(idx).copied().unwrap_or(false) {
                    let mut sub = Vec::new();
                    match ty {
                        C11Type::Struct(sub_id) => {
                            self.collect_member_paths(false, *sub_id, field_name, &mut sub);
                        }
                        C11Type::Union(sub_id) => {
                            self.collect_member_paths(true, *sub_id, field_name, &mut sub);
                        }
                        _ => {}
                    }
                    for mut rest in sub {
                        let mut path = Vec::with_capacity(1 + rest.len());
                        path.push((true, agg_id, idx, ty.clone()));
                        path.append(&mut rest);
                        paths.push(path);
                    }
                } else if name == field_name {
                    paths.push(vec![(true, agg_id, idx, ty.clone())]);
                }
            }
        }
    }

    /// True when `name` resolves through more than one direct/promoted path:
    /// a name injected by anonymous members must not collide with a direct
    /// member or a sibling injection (C11 6.7.2.1p17; clang 21.1.8
    /// `-std=gnu11` 2026-12-18 rejects the definition with "member of
    /// anonymous struct redeclares 'x'", rc=1).
    pub(crate) fn member_ambiguous(&self, ty: &C11Type, name: &str) -> bool {
        let (is_union, agg_id) = match ty {
            C11Type::Struct(sid) => (false, *sid),
            C11Type::Union(uid) => (true, *uid),
            _ => return false,
        };
        let mut paths = Vec::new();
        self.collect_member_paths(is_union, agg_id, name, &mut paths);
        paths.len() > 1
    }

    /// Folds a compile-time `offsetof(type, member)` to its byte offset by
    /// resolving the member path (with anonymous-member promotion) and summing
    /// each step's layout offset from the interned IR `TypeTable`, so
    /// anonymous nesting and union steps match the VM/native layout exactly.
    pub(crate) fn offsetof_fold(&self, ty: &C11Type, member: &str) -> Option<u64> {
        self.offsetof_segment(ty, member)
            .map(|(offset, _member_ty)| offset)
    }

    /// Resolves one `offsetof` member-designator segment to its
    /// `(byte_offset, member_type)` inside `ty`. Direct and promoted members
    /// fold through the interned IR layout (union steps contribute 0,
    /// bit-field members are rejected, ISO C constraint). The flexible array
    /// member is not a regular field: it resolves through the layout's
    /// `flex_member` offset (C11 6.7.2.1p18 / GNU,
    /// offsetof(struct setup_data, data) == 16) both when it is a direct
    /// member of `ty` and when it sits behind anonymous struct/union members
    /// (kernel `__TRAILING_OVERLAP`, include/linux/stddef.h:174). An
    /// ambiguous promoted name (C11 6.7.2.1p17) returns `None` so the caller
    /// reports the diagnostic instead of silently folding the first match.
    pub(crate) fn offsetof_segment(&self, ty: &C11Type, name: &str) -> Option<(u64, C11Type)> {
        let (is_union, agg_id) = match ty {
            C11Type::Struct(sid) => (false, *sid),
            C11Type::Union(uid) => (true, *uid),
            _ => return None,
        };
        let mut paths = Vec::new();
        self.collect_member_paths(is_union, agg_id, name, &mut paths);
        if paths.len() > 1 {
            return None;
        }
        if let Some(path) = paths.pop() {
            let mut offset = 0u64;
            for (step_union, step_aid, field_idx, _field_ty) in &path {
                if *step_union {
                    let def = self.unions.get(*step_aid)?;
                    self.table.get(def.ir_id)?;
                    continue; // every union member starts at byte 0
                }
                let def = self.structs.get(*step_aid)?;
                let c11_field = def.fields.get(*field_idx)?;
                if c11_field.bitfield.is_some() {
                    return None;
                }
                let ir_id = def.ir_id;
                match self.table.get(ir_id) {
                    Some(TypeKind::Struct { fields, .. }) => {
                        offset += fields.get(*field_idx).map(|f| f.byte_offset)?;
                    }
                    _ => return None,
                }
            }
            let member_ty = path.last().map(|step| step.3.clone())?;
            return Some((offset, member_ty));
        }
        if !is_union {
            if let Some((flex_name, flex_ty, flex_off, _)) =
                self.structs.get(agg_id)?.flex_member.as_ref()
            {
                if flex_name == name {
                    return Some((
                        *flex_off,
                        C11Type::Vla(Box::new(flex_member_elem_type(flex_ty))),
                    ));
                }
            }
        }
        self.flex_in_anon_chain(is_union, agg_id, name, 0)
    }

    /// Resolves a flexible array member (direct or promoted through
    /// anonymous struct/union members) to its element type and byte offset.
    pub(crate) fn flex_member_info(&self, ty: &C11Type, name: &str) -> Option<(C11Type, u64)> {
        let (is_union, agg_id) = match ty {
            C11Type::Struct(sid) => (false, *sid),
            C11Type::Union(uid) => (true, *uid),
            _ => return None,
        };
        if !is_union
            && let Some((flex_name, flex_ty, flex_off, _)) =
                self.structs.get(agg_id)?.flex_member.as_ref()
            && flex_name == name
        {
            return Some((flex_member_elem_type(flex_ty), *flex_off));
        }
        let (off, member_ty) = self.flex_in_anon_chain(is_union, agg_id, name, 0)?;
        let elem = match member_ty {
            C11Type::Vla(inner) => *inner,
            other => other,
        };
        Some((elem, off))
    }

    /// Depth-first search for a flexible array member named `name` behind
    /// anonymous struct/union members only (C11 6.7.2.1p15 keeps promoted
    /// names unqualified); `base` is the byte offset accumulated for the
    /// enclosing anonymous chain so far.
    fn flex_in_anon_chain(
        &self,
        is_union: bool,
        agg_id: usize,
        name: &str,
        base: u64,
    ) -> Option<(u64, C11Type)> {
        if is_union {
            let def = self.unions.get(agg_id)?;
            for (idx, (_n, ty)) in def.fields.iter().enumerate() {
                if !def.anon_flags.get(idx).copied().unwrap_or(false) {
                    continue;
                }
                // every union member starts at byte 0
                if let Some(hit) = self.flex_behind_child(ty, name, base) {
                    return Some(hit);
                }
            }
            None
        } else {
            let def = self.structs.get(agg_id)?;
            for (idx, f) in def.fields.iter().enumerate() {
                if !f.is_anonymous {
                    continue;
                }
                let foff = match self.table.get(def.ir_id) {
                    Some(TypeKind::Struct { fields, .. }) => {
                        fields.get(idx).map(|ir_f| ir_f.byte_offset)?
                    }
                    _ => return None,
                };
                if let Some(hit) = self.flex_behind_child(&f.ty, name, base + foff) {
                    return Some(hit);
                }
            }
            None
        }
    }

    /// One anonymous-chain step: a struct child resolves its own
    /// `flex_member` first (C11 6.7.2.1p18), both child kinds recurse into
    /// their anonymous members.
    fn flex_behind_child(&self, ty: &C11Type, name: &str, base: u64) -> Option<(u64, C11Type)> {
        match ty {
            C11Type::Struct(sid) => {
                let def = self.structs.get(*sid)?;
                if let Some((flex_name, flex_ty, flex_off, _)) = def.flex_member.as_ref() {
                    if flex_name == name {
                        return Some((
                            base + *flex_off,
                            C11Type::Vla(Box::new(flex_member_elem_type(flex_ty))),
                        ));
                    }
                }
                self.flex_in_anon_chain(false, *sid, name, base)
            }
            C11Type::Union(uid) => self.flex_in_anon_chain(true, *uid, name, base),
            _ => None,
        }
    }
}

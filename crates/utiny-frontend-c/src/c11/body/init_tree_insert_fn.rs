//! r14 card 2: designator path resolution and tree insertion for brace
//! initializers (`init_tree_fn.rs` holds the tree and builder).

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Field indices from `ty` down to the member `fname`: the direct field,
    /// or the unique path promoted through anonymous struct/union members.
    fn resolve_field_path(&self, ty: &C11Type, fname: &str) -> Option<Vec<usize>> {
        match ty.strip_aligned() {
            C11Type::Struct(sid) => {
                if let Some(idx) = self.env.structs[*sid]
                    .fields
                    .iter()
                    .position(|f| f.name == fname)
                {
                    return Some(vec![idx]);
                }
                let mut paths = Vec::new();
                self.env
                    .collect_member_paths(false, *sid, fname, &mut paths);
                match paths.as_slice() {
                    [path] => Some(path.iter().map(|(_, _, idx, _)| *idx).collect()),
                    _ => None,
                }
            }
            C11Type::Union(uid) => {
                if let Some(idx) = self.env.unions[*uid]
                    .fields
                    .iter()
                    .position(|(n, _)| n == fname)
                {
                    return Some(vec![idx]);
                }
                let mut paths = Vec::new();
                self.env.collect_member_paths(true, *uid, fname, &mut paths);
                match paths.as_slice() {
                    [path] => Some(path.iter().map(|(_, _, idx, _)| *idx).collect()),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Resolves the designator list of one item into `tree`; returns the
    /// top-level index the cursor continues after.
    pub(super) fn insert_desig<'e>(
        &mut self,
        tree: &mut InitTree<'e>,
        ty: &C11Type,
        steps: &[InitDesigStep],
        item: &'e InitItem,
        lspan: &Range<usize>,
    ) -> C11Result<usize> {
        let Some(first) = steps.first() else {
            return Err(self.value_error(lspan, "empty initializer designator"));
        };
        let top = match first {
            InitDesigStep::Field(fname) => {
                if let Some(elem) = self.direct_flex_elem(ty, fname) {
                    self.insert_flex_field_desig(tree, &elem, &steps[1..], item, lspan)?;
                    let flen = match ty.strip_aligned() {
                        C11Type::Struct(sid) => self.env.structs[*sid].fields.len(),
                        _ => 0,
                    };
                    return Ok(flen.saturating_sub(1));
                }
                self.resolve_field_path(ty, fname)
                    .ok_or_else(|| self.field_missing_error(ty, fname, lspan))?[0]
            }
            InitDesigStep::Index(ci) => {
                let C11Type::Array(_, len) = ty.strip_aligned() else {
                    return Err(self.index_designator_error(ty, lspan));
                };
                if *ci < 0 || (*ci as u128) >= u128::from(*len) {
                    return Err(c11_error(
                        self.file,
                        lspan.clone(),
                        "E-TYPE-ARRAY-INIT",
                        "type_check",
                        format!("array designator index {ci} out of bounds for length {len}"),
                    ));
                }
                *ci as usize
            }
        };
        self.insert_desig_into(tree, ty, steps, item, lspan)?;
        Ok(top)
    }

    pub(super) fn insert_desig_into<'e>(
        &mut self,
        node: &mut InitTree<'e>,
        ty: &C11Type,
        steps: &[InitDesigStep],
        item: &'e InitItem,
        lspan: &Range<usize>,
    ) -> C11Result<()> {
        let Some((first, rest)) = steps.split_first() else {
            return Err(self.value_error(lspan, "empty initializer designator"));
        };
        match first {
            InitDesigStep::Field(fname) => {
                if let Some(elem) = self.direct_flex_elem(ty, fname) {
                    return self.insert_flex_field_desig(node, &elem, rest, item, lspan);
                }
                let path = self
                    .resolve_field_path(ty, fname)
                    .ok_or_else(|| self.field_missing_error(ty, fname, lspan))?;
                self.insert_field_path(node, ty, &path, rest, item, lspan)
            }
            InitDesigStep::Index(ci) => {
                let C11Type::Array(elem, len) = ty.strip_aligned() else {
                    return Err(self.index_designator_error(ty, lspan));
                };
                if *ci < 0 || (*ci as u128) >= u128::from(*len) {
                    return Err(c11_error(
                        self.file,
                        lspan.clone(),
                        "E-TYPE-ARRAY-INIT",
                        "type_check",
                        format!("array designator index {ci} out of bounds for length {len}"),
                    ));
                }
                let child_ty = (**elem).clone();
                let idx = *ci as usize;
                let InitTree::Array(slots) = node else {
                    return Err(self.value_error(lspan, "initializer tree/type mismatch"));
                };
                if rest.is_empty() {
                    slots[idx] = Some(InitTree::Leaf(item));
                    Ok(())
                } else {
                    let child = self.node_or_empty(&mut slots[idx], &child_ty, lspan)?;
                    self.insert_desig_into(child, &child_ty, rest, item, lspan)
                }
            }
        }
    }

    fn insert_field_path<'e>(
        &mut self,
        tree: &mut InitTree<'e>,
        ty: &C11Type,
        path: &[usize],
        rest: &[InitDesigStep],
        item: &'e InitItem,
        lspan: &Range<usize>,
    ) -> C11Result<()> {
        let Some((&idx, path_tail)) = path.split_first() else {
            return Err(self.value_error(lspan, "empty field path"));
        };
        let deeper = !path_tail.is_empty() || !rest.is_empty();
        match (ty.strip_aligned(), tree) {
            (C11Type::Struct(sid), InitTree::Struct(slots, _)) => {
                let fty = self.env.structs[*sid].fields[idx].ty.clone();
                if deeper {
                    let node = self.node_or_empty(&mut slots[idx], &fty, lspan)?;
                    self.insert_deeper(node, &fty, path_tail, rest, item, lspan)
                } else if matches!(&slots[idx], Some(InitTree::Leaf(_)) | None) {
                    slots[idx] = Some(InitTree::Leaf(item));
                    Ok(())
                } else {
                    Err(self.value_error(lspan, "conflicting designators for one field"))
                }
            }
            (C11Type::Union(uid), InitTree::Union(chosen)) => {
                let fty = self.env.unions[*uid].fields[idx].1.clone();
                if chosen.as_ref().is_some_and(|(ci, _)| *ci != idx) {
                    return Err(self.union_init_error(lspan));
                }
                if !deeper {
                    *chosen = Some((idx, Box::new(InitTree::Leaf(item))));
                    return Ok(());
                }
                if chosen.is_none() {
                    let empty = self.empty_tree(&fty).ok_or_else(|| {
                        self.value_error(lspan, "designator descends into a non-aggregate")
                    })?;
                    *chosen = Some((idx, Box::new(empty)));
                }
                let child = &mut chosen.as_mut().expect("chosen was just filled").1;
                if matches!(**child, InitTree::Leaf(_)) {
                    return Err(self.value_error(lspan, "conflicting designators for one field"));
                }
                self.insert_deeper(child, &fty, path_tail, rest, item, lspan)
            }
            _ => Err(self.value_error(lspan, "initializer tree/type mismatch")),
        }
    }

    fn insert_deeper<'e>(
        &mut self,
        node: &mut InitTree<'e>,
        ty: &C11Type,
        path_tail: &[usize],
        rest: &[InitDesigStep],
        item: &'e InitItem,
        lspan: &Range<usize>,
    ) -> C11Result<()> {
        if path_tail.is_empty() {
            self.insert_desig_into(node, ty, rest, item, lspan)
        } else {
            self.insert_field_path(node, ty, path_tail, rest, item, lspan)
        }
    }
}

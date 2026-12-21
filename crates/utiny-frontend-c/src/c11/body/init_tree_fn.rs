//! r14 card 2: designated-initializer trees for brace initializers.
//!
//! Resolves designators (including chained `.a.b` / `[i].x` paths and names
//! promoted through anonymous struct/union members, C11 6.7.2.1p13) into a
//! tree mirroring the aggregate type; `lower_initializer_list_fn.rs` lowers
//! the tree to IR values.

use super::*;

pub(super) enum InitTree<'e> {
    Leaf(&'e InitItem),
    Array(Vec<Option<InitTree<'e>>>),
    Struct(Vec<Option<InitTree<'e>>>),
    Union(Option<(usize, Box<InitTree<'e>>)>),
}

impl InitTree<'_> {
    pub(super) fn can_branch(&self) -> bool {
        match self {
            Self::Leaf(it) => it.can_branch(),
            Self::Array(v) | Self::Struct(v) => v.iter().flatten().any(Self::can_branch),
            Self::Union(c) => c.as_ref().is_some_and(|(_, n)| n.can_branch()),
        }
    }
}

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn empty_tree<'e>(&self, ty: &C11Type) -> Option<InitTree<'e>> {
        Some(match ty.strip_aligned() {
            C11Type::Array(_, len) => InitTree::Array((0..*len as usize).map(|_| None).collect()),
            C11Type::Struct(sid) => InitTree::Struct(
                (0..self.env.structs[*sid].fields.len())
                    .map(|_| None)
                    .collect(),
            ),
            C11Type::Union(_) => InitTree::Union(None),
            _ => return None,
        })
    }

    pub(super) fn value_error(&self, span: &Range<usize>, msg: &str) -> Box<Diagnostic> {
        c11_error(self.file, span.clone(), "E-TYPE-ASSIGN", "type_check", msg)
    }

    pub(super) fn union_init_error(&self, lspan: &Range<usize>) -> Box<Diagnostic> {
        c11_error(
            self.file,
            lspan.clone(),
            "E-TYPE-UNION-INIT",
            "type_check",
            "union initializer may initialize only one member",
        )
    }

    pub(super) fn field_missing_error(
        &self,
        ty: &C11Type,
        fname: &str,
        lspan: &Range<usize>,
    ) -> Box<Diagnostic> {
        match ty.strip_aligned() {
            C11Type::Struct(sid) => c11_error(
                self.file,
                lspan.clone(),
                "E-TYPE-UNKNOWN-FIELD",
                "type_check",
                format!(
                    "struct {} has no field {fname}",
                    self.env.structs[*sid].name
                ),
            ),
            C11Type::Union(uid) => c11_error(
                self.file,
                lspan.clone(),
                "E-TYPE-UNKNOWN-FIELD",
                "type_check",
                format!("union {} has no field {fname}", self.env.unions[*uid].name),
            ),
            C11Type::Array(..) => c11_error(
                self.file,
                lspan.clone(),
                "E-TYPE-ARRAY-INIT",
                "type_check",
                "field designator cannot initialize an array",
            ),
            _ => self.value_error(lspan, "field designator applied to a non-aggregate type"),
        }
    }

    pub(super) fn index_designator_error(
        &self,
        ty: &C11Type,
        lspan: &Range<usize>,
    ) -> Box<Diagnostic> {
        match ty.strip_aligned() {
            C11Type::Struct(_) => c11_error(
                self.file,
                lspan.clone(),
                "E-TYPE-STRUCT-INIT",
                "type_check",
                "array designator cannot initialize a struct",
            ),
            C11Type::Union(_) => c11_error(
                self.file,
                lspan.clone(),
                "E-TYPE-UNION-INIT",
                "type_check",
                "array designator cannot initialize a union",
            ),
            _ => self.value_error(lspan, "array designator applied to a non-array type"),
        }
    }

    pub(super) fn node_or_empty<'s, 'e>(
        &self,
        slot: &'s mut Option<InitTree<'e>>,
        ty: &C11Type,
        lspan: &Range<usize>,
    ) -> C11Result<&'s mut InitTree<'e>> {
        if slot.is_none() {
            let empty = self.empty_tree(ty).ok_or_else(|| {
                self.value_error(lspan, "designator descends into a non-aggregate")
            })?;
            *slot = Some(empty);
        }
        match slot.as_mut().expect("slot was just filled") {
            InitTree::Leaf(_) => {
                Err(self.value_error(lspan, "conflicting designators for one field"))
            }
            node => Ok(node),
        }
    }

    pub(super) fn build_init_tree<'e>(
        &mut self,
        items: &'e [(Option<InitDesig>, InitItem)],
        expected: &C11Type,
        lspan: &Range<usize>,
    ) -> C11Result<InitTree<'e>> {
        let mut tree = self
            .empty_tree(expected)
            .ok_or_else(|| self.value_error(lspan, "brace initializer list for a scalar type"))?;
        // A union brace list may repeat designators that descend into fields
        // of the same anonymous struct member (kernel `struct uid_gid_map`),
        // but positional over-initialization and conflicting union members
        // stay rejected (`insert_field_path` checks the latter per item).
        if matches!(expected.strip_aligned(), C11Type::Union(_))
            && items.len() > 1
            && items.iter().any(|(desig, _)| desig.is_none())
        {
            return Err(self.union_init_error(lspan));
        }
        let limit = match expected.strip_aligned() {
            C11Type::Array(_, len) => *len as usize,
            C11Type::Struct(sid) => self.env.structs[*sid].fields.len(),
            C11Type::Union(_) => 1,
            _ => 0,
        };
        let mut cursor = 0usize;
        for (desig, item) in items {
            if let Some(d) = desig {
                cursor = self.insert_desig(&mut tree, expected, &d.steps, item, lspan)? + 1;
            } else {
                if cursor >= limit {
                    let (code, msg) = match expected.strip_aligned() {
                        C11Type::Array(_, len) => (
                            "E-TYPE-ARRAY-INIT",
                            format!("too many initializers for array of length {len}"),
                        ),
                        C11Type::Struct(sid) => (
                            "E-TYPE-STRUCT-INIT",
                            format!(
                                "too many initializers for struct {}",
                                self.env.structs[*sid].name
                            ),
                        ),
                        _ => ("E-TYPE-ASSIGN", "too many initializers".to_owned()),
                    };
                    return Err(c11_error(self.file, lspan.clone(), code, "type_check", msg));
                }
                match (&mut tree, expected.strip_aligned()) {
                    (InitTree::Array(slots), C11Type::Array(..)) => {
                        slots[cursor] = Some(InitTree::Leaf(item));
                    }
                    (InitTree::Struct(slots), C11Type::Struct(_)) => {
                        slots[cursor] = Some(InitTree::Leaf(item));
                    }
                    (InitTree::Union(chosen), C11Type::Union(_)) => {
                        *chosen = Some((0, Box::new(InitTree::Leaf(item))));
                    }
                    _ => return Err(self.value_error(lspan, "initializer tree/type mismatch")),
                }
                cursor += 1;
            }
        }
        Ok(tree)
    }
}

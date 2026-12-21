//! r18-c51: flexible-array-member initializer trees (ISO C11 6.7.2.1p18).
//! Positional items after the fixed fields and `.member = ...` /
//! `.member[i].field = ...` designators grow a dynamically sized Array tree
//! whose length is the highest index written (empty `{}` has length 0).

use super::*;

const MAX_FLEX_INIT_ELEMENTS: u64 = 1_000_000;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Direct flexible array member of `ty` (promoted anonymous members are
    /// resolved by member access/offsetof, not by the initializer tree).
    pub(super) fn direct_flex_elem(&self, ty: &C11Type, fname: &str) -> Option<C11Type> {
        let C11Type::Struct(sid) = ty.strip_aligned() else {
            return None;
        };
        let (name, fty, _, _) = self.env.structs[*sid].flex_member.as_ref()?;
        (name == fname).then(|| flex_member_elem_type(fty))
    }

    pub(super) fn flex_elem_is_char(&self, elem: &C11Type) -> bool {
        matches!(
            elem.strip_aligned(),
            C11Type::Char | C11Type::SChar | C11Type::UChar
        )
    }

    /// Byte length of a string literal tail (`N + 1`, including the NUL).
    pub(super) fn flex_string_tail_len(&self, item: &InitItem) -> Option<u64> {
        match item {
            InitItem::Expr(Expr::StringLit(bytes, _)) => Some(bytes.len() as u64 + 1),
            InitItem::List(items, _) => match items.as_slice() {
                [(None, InitItem::Expr(Expr::StringLit(bytes, _)))] => Some(bytes.len() as u64 + 1),
                _ => None,
            },
            _ => None,
        }
    }

    fn flex_limit_error(&self, lspan: &Range<usize>) -> Box<Diagnostic> {
        let mut diag = c11_error(
            self.file,
            lspan.clone(),
            "E-IR-AGGREGATE-SIZE",
            "type_check",
            "flexible array initializer exceeds the 16 MiB by-value aggregate limit",
        );
        diag.help = Box::new(vec![
            utiny_ir::v2::types::OVERSIZE_AGGREGATE_HELP.to_owned(),
        ]);
        diag
    }

    pub(super) fn check_flex_len(
        &self,
        len: u64,
        elem: &C11Type,
        lspan: &Range<usize>,
    ) -> C11Result<()> {
        let (esize, _) = self.env.size_and_align(elem).unwrap_or((1, 1));
        let esize = esize.max(1);
        let bytes = u128::from(len).saturating_mul(u128::from(esize));
        if len > MAX_FLEX_INIT_ELEMENTS || bytes > u128::from(MAX_BY_VALUE_AGGREGATE_BYTES) {
            return Err(self.flex_limit_error(lspan));
        }
        Ok(())
    }

    fn flex_index_bounds_error(&self, ci: i128, lspan: &Range<usize>) -> Box<Diagnostic> {
        c11_error(
            self.file,
            lspan.clone(),
            "E-TYPE-ARRAY-INIT",
            "type_check",
            format!("array designator index {ci} out of bounds for flexible array"),
        )
    }

    pub(super) fn build_flex_tail_tree<'e>(
        &mut self,
        item: &'e InitItem,
        elem: &C11Type,
        lspan: &Range<usize>,
    ) -> C11Result<InitTree<'e>> {
        if self.flex_elem_is_char(elem)
            && let Some(len) = self.flex_string_tail_len(item)
        {
            self.check_flex_len(len, elem, lspan)?;
            return Ok(InitTree::Leaf(item));
        }
        match item {
            InitItem::List(items, ilspan) => self.build_flex_array_tree(items, elem, ilspan),
            _ => {
                self.check_flex_len(1, elem, lspan)?;
                Ok(InitTree::Array(vec![Some(InitTree::Leaf(item))]))
            }
        }
    }

    fn build_flex_array_tree<'e>(
        &mut self,
        items: &'e [(Option<InitDesig>, InitItem)],
        elem: &C11Type,
        lspan: &Range<usize>,
    ) -> C11Result<InitTree<'e>> {
        let mut cursor = 0usize;
        let mut max_len = 0usize;
        for (desig, _) in items {
            if let Some(d) = desig {
                if let Some(InitDesigStep::Index(ci)) = d.steps.first()
                    && *ci >= 0
                {
                    cursor = *ci as usize + 1;
                    max_len = max_len.max(cursor);
                }
            } else {
                cursor += 1;
                max_len = max_len.max(cursor);
            }
        }
        self.check_flex_len(max_len as u64, elem, lspan)?;
        let mut slots: Vec<Option<InitTree<'e>>> = (0..max_len).map(|_| None).collect();
        let mut cursor = 0usize;
        for (desig, item) in items {
            if let Some(d) = desig {
                if let Some(InitDesigStep::Index(ci)) = d.steps.first()
                    && *ci >= 0
                {
                    cursor = *ci as usize + 1;
                }
                self.insert_flex_steps(&mut slots, elem, &d.steps, item, lspan)?;
            } else {
                if cursor >= slots.len() {
                    self.check_flex_len((cursor + 1) as u64, elem, lspan)?;
                    slots.resize_with(cursor + 1, || None);
                }
                slots[cursor] = Some(InitTree::Leaf(item));
                cursor += 1;
            }
        }
        Ok(InitTree::Array(slots))
    }

    fn insert_flex_steps<'e>(
        &mut self,
        slots: &mut Vec<Option<InitTree<'e>>>,
        elem: &C11Type,
        steps: &[InitDesigStep],
        item: &'e InitItem,
        lspan: &Range<usize>,
    ) -> C11Result<()> {
        let Some((first, rest)) = steps.split_first() else {
            return Err(self.value_error(lspan, "empty initializer designator"));
        };
        let InitDesigStep::Index(ci) = first else {
            let fname = match first {
                InitDesigStep::Field(f) => f,
                InitDesigStep::Index(_) => unreachable!(),
            };
            return Err(self.field_missing_error(
                &C11Type::Array(Box::new(elem.clone()), 0),
                fname,
                lspan,
            ));
        };
        if *ci < 0 {
            return Err(self.flex_index_bounds_error(*ci, lspan));
        }
        let idx = *ci as usize;
        if idx >= slots.len() {
            self.check_flex_len((idx + 1) as u64, elem, lspan)?;
            slots.resize_with(idx + 1, || None);
        }
        if rest.is_empty() {
            slots[idx] = Some(InitTree::Leaf(item));
            Ok(())
        } else {
            let child = self.node_or_empty(&mut slots[idx], elem, lspan)?;
            self.insert_desig_into(child, elem, rest, item, lspan)
        }
    }

    /// Handles a `.flex = ...` or `.flex[...]` designator at any struct-tree
    /// node whose type has a direct flexible array member named accordingly.
    pub(super) fn insert_flex_field_desig<'e>(
        &mut self,
        tree: &mut InitTree<'e>,
        elem: &C11Type,
        rest: &[InitDesigStep],
        item: &'e InitItem,
        lspan: &Range<usize>,
    ) -> C11Result<()> {
        let InitTree::Struct(_, flex) = tree else {
            return Err(self.value_error(lspan, "initializer tree/type mismatch"));
        };
        if rest.is_empty() {
            if flex.is_some() {
                return Err(self.value_error(lspan, "conflicting designators for one field"));
            }
            let tail = self.build_flex_tail_tree(item, elem, lspan)?;
            *flex = Some(Box::new(tail));
            return Ok(());
        }
        let Some(first) = rest.first() else {
            return Err(self.value_error(lspan, "empty initializer designator"));
        };
        let ci = match first {
            InitDesigStep::Index(ci) => *ci,
            InitDesigStep::Field(fname) => {
                return Err(self.field_missing_error(
                    &C11Type::Array(Box::new(elem.clone()), 0),
                    fname,
                    lspan,
                ));
            }
        };
        if ci < 0 {
            return Err(self.flex_index_bounds_error(ci, lspan));
        }
        let idx = ci as usize;
        if flex
            .as_ref()
            .is_some_and(|n| matches!(**n, InitTree::Leaf(_)))
        {
            return Err(self.value_error(lspan, "conflicting designators for one field"));
        }
        if flex.is_none() {
            *flex = Some(Box::new(InitTree::Array(Vec::new())));
        }
        let node = flex.as_mut().expect("flex node filled").as_mut();
        let InitTree::Array(slots) = node else {
            return Err(self.value_error(lspan, "initializer tree/type mismatch"));
        };
        if slots.len() <= idx {
            self.check_flex_len((idx + 1) as u64, elem, lspan)?;
            slots.resize_with(idx + 1, || None);
        }
        let child_rest = &rest[1..];
        if child_rest.is_empty() {
            slots[idx] = Some(InitTree::Leaf(item));
            Ok(())
        } else {
            let child = self.node_or_empty(&mut slots[idx], elem, lspan)?;
            self.insert_desig_into(child, elem, child_rest, item, lspan)
        }
    }

    pub(super) fn flex_tail_len(&self, tail: &InitTree<'_>, span: &Range<usize>) -> C11Result<u64> {
        match tail {
            InitTree::Array(slots) => Ok(slots.len() as u64),
            InitTree::Leaf(item) => self.flex_string_tail_len(item).ok_or_else(|| {
                c11_error(
                    self.file,
                    span.clone(),
                    "E-TYPE-STRUCT-INIT",
                    "type_check",
                    "flexible array member initializer must be a brace list or string literal",
                )
            }),
            _ => Err(self.value_error(span, "initializer shape does not match flexible array")),
        }
    }
}

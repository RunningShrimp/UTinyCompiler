//! r14 card 2: brace-enclosed initializer lists lowered from the designator
//! tree (`init_tree_fn.rs`). Branchy elements are built into temporaries first
//! (r14 card 1), which keeps pending values off the IR stack across branches.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_initializer_list(
        &mut self,
        init: &InitItem,
        expected: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<()> {
        let InitItem::List(items, lspan) = init else {
            unreachable!("lower_initializer_list is called only for InitItem::List");
        };
        if !matches!(
            expected.strip_aligned(),
            C11Type::Array(..) | C11Type::Struct(_) | C11Type::Union(_)
        ) {
            if items.is_empty() {
                let ir = self.env.intern_ir(expected);
                self.emit(InstructionV2::ZeroInit(ir));
                return Ok(());
            }
            if items.len() != 1 || items[0].0.is_some() {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-TYPE-ASSIGN",
                    "type_check",
                    "scalar initializer list must contain a single expression",
                ));
            }
            return self.lower_initializer(&items[0].1, expected, lspan);
        }
        let tree = self.build_init_tree(items, expected, lspan)?;
        self.lower_init_tree(&tree, expected, lspan)
    }

    pub(super) fn lower_init_tree(
        &mut self,
        node: &InitTree<'_>,
        expected: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<()> {
        match (node, expected.strip_aligned()) {
            (
                InitTree::Leaf(InitItem::Expr(expr)),
                C11Type::Array(..) | C11Type::Struct(_) | C11Type::Union(_),
            ) if matches!(
                self.expr_static_ty(expr),
                Some(t) if !matches!(
                    t.strip_aligned(),
                    C11Type::Array(..) | C11Type::Struct(_) | C11Type::Union(_)
                )
            ) =>
            {
                // C11 6.7.9p17 brace elision: a scalar initializer for an
                // aggregate starts initializing its first member (`{0}`).
                // An aggregate-typed expression (compound literal or struct
                // value) initializes the whole object instead.
                let single =
                    InitItem::List(vec![(None, InitItem::Expr(expr.clone()))], span.clone());
                self.lower_initializer_list(&single, expected, span)
            }
            (InitTree::Leaf(item), _) => self.lower_initializer(item, expected, span),
            (InitTree::Array(slots), C11Type::Array(elem_ty, len)) => {
                self.lower_array_tree_slots(slots, elem_ty, *len, span)
            }
            (InitTree::Struct(slots, flex), C11Type::Struct(sid)) => {
                if flex.is_some() {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-STRUCT-INIT",
                        "type_check",
                        format!(
                            "flexible array member is only supported in file-scope initializers (struct {})",
                            self.env.structs[*sid].name
                        ),
                    ));
                }
                self.lower_struct_fixed_tree(slots, *sid, span)
            }
            (InitTree::Union(chosen), C11Type::Union(uid)) => {
                let udef = self.env.unions[*uid].clone();
                match chosen {
                    None => {
                        self.emit(InstructionV2::ZeroInit(udef.ir_id));
                        Ok(())
                    }
                    Some((fidx, child)) => {
                        let fty = udef.fields[*fidx].1.clone();
                        self.lower_init_tree(child, &fty, span)?;
                        self.emit(InstructionV2::MakeUnion {
                            ty: udef.ir_id,
                            field_idx: *fidx,
                        });
                        Ok(())
                    }
                }
            }
            _ => Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-ASSIGN",
                "type_check",
                "initializer shape does not match the declared type",
            )),
        }
    }
}

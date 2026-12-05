use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    pub(super) fn lower_for_loop(&mut self, pat: &Pattern, iter: &Expr, body: &Block) {
        let iter_ty = self.expr_ty(iter);
        // `for x in a..b` / `a..=b`: desugar to a while loop over a counter cell.
        if let Ty::Range { elem, inclusive } = &iter_ty {
            self.lower_range_for_loop(pat, iter, body, elem, *inclusive);
            return;
        }
        // Materialize the iterator closure into a slot.
        let item_ty = self.iterator_item_ty_of(&iter_ty);
        // `for x in &vec` / `&[T]` / `&[T; N]`: make a slice-ref iterator closure.
        let over_ref_slice = matches!(&iter_ty, Ty::Ref { inner, .. }
            if matches!(inner.as_ref(), Ty::Vec(_) | Ty::Slice(_) | Ty::Array { .. }));
        let (iter_slot, item_ty) = if over_ref_slice {
            let closure_front = Ty::Iter {
                item: Box::new(item_ty.clone()),
                kind: super::super::types::IterKind::SliceRef,
            };
            let slot = self.new_cell_slot(&closure_front);
            self.alloc_cell(slot);
            self.lower_expr(iter);
            // The value is `&slice`; deref it to the slice value the iterator expects.
            let ref_ptr = self.ty_id(&iter_ty);
            self.emit(Inst::LoadPtrAt {
                ptr_ty: ref_ptr,
                volatile: false,
                atomic: false,
                source: iter.span.clone(),
            });
            self.make_slice_iterator(&iter_ty, &iter.span);
            self.store_slot(slot);
            (slot, item_ty)
        } else {
            let iter_slot = self.new_cell_slot(&iter_ty);
            self.alloc_cell(iter_slot);
            self.lower_expr(iter);
            self.store_slot(iter_slot);
            (iter_slot, item_ty)
        };
        let test_block = self.new_block();
        let body_block = self.new_block();
        let end_block = self.new_block();
        self.loop_stack.push((test_block, end_block));
        self.jump(test_block);
        self.set_block(test_block);
        // next() -> Option<Item>
        self.load_slot(iter_slot);
        let next_ty = self.ty_id(&Ty::Iter {
            item: Box::new(item_ty.clone()),
            kind: super::super::types::IterKind::Adapter,
        });
        self.emit(Inst::CallIndirectAt {
            func_ty: next_ty,
            source: iter.span.clone(),
        });
        let opt_front = Ty::Option(Box::new(item_ty.clone()));
        let opt_slot = self.new_cell_slot(&opt_front);
        self.alloc_cell(opt_slot);
        self.store_slot(opt_slot);
        self.load_slot(opt_slot);
        let e = self.ty_id(&opt_front);
        self.emit(Inst::TaggedEnumTag { ty: e });
        self.const_int(&Ty::Int(super::super::types::IntKind::U32), 0);
        self.emit(Inst::CompareAt {
            ty: self.cx.table.u32_id(),
            op: CompareOpV2::Eq,
            source: iter.span.clone(),
        });
        self.branch(body_block, end_block);
        self.set_block(body_block);
        self.push_scope();
        // Bind pattern to the payload.
        self.load_slot(opt_slot);
        self.emit(Inst::TaggedEnumPayloadAt {
            ty: e,
            variant_idx: 0,
            field_idx: 0,
            source: iter.span.clone(),
        });
        self.bind_pattern(pat, &item_ty, None);
        self.lower_block(body);
        self.pop_scope();
        self.jump(test_block);
        self.loop_stack.pop();
        self.set_block(end_block);
    }

    /// `for x in a..b` desugared: `cur = a; while cur < b { let x = cur; cur += 1; body }`.
    fn lower_range_for_loop(
        &mut self,
        pat: &Pattern,
        iter: &Expr,
        body: &Block,
        elem: &Ty,
        inclusive: bool,
    ) {
        let elem = elem.resolve_defaults();
        let (start_e, end_e) = match &iter.kind {
            ExprKind::Range { start, end, .. } => (start.as_deref(), end.as_deref()),
            _ => (None, None),
        };
        let cur_slot = self.new_cell_slot(&elem);
        self.alloc_cell(cur_slot);
        if let Some(s) = start_e {
            self.lower_expr(s);
            let st = self.expr_ty(s);
            self.emit_cast(&st, &elem);
        } else {
            self.const_int(&elem, 0);
        }
        self.apply_coercion(start_e.map(|e| &e.span).unwrap_or(&iter.span));
        self.store_slot(cur_slot);
        let end_slot = self.new_cell_slot(&elem);
        self.alloc_cell(end_slot);
        match end_e {
            Some(e) => {
                self.lower_expr(e);
                let et = self.expr_ty(e);
                self.emit_cast(&et, &elem);
                self.apply_coercion(&e.span);
            }
            None => self.const_int(
                &Ty::Int(super::super::types::IntKind::I64),
                i64::MAX as i128,
            ),
        }
        self.store_slot(end_slot);

        let test_block = self.new_block();
        let body_block = self.new_block();
        let end_block = self.new_block();
        self.loop_stack.push((test_block, end_block));
        self.jump(test_block);
        self.set_block(test_block);
        let elem_id = self.ty_id(&elem);
        self.load_slot(cur_slot);
        self.load_slot(end_slot);
        self.emit(Inst::CompareAt {
            ty: elem_id,
            op: if inclusive {
                CompareOpV2::Le
            } else {
                CompareOpV2::Lt
            },
            source: iter.span.clone(),
        });
        self.branch(body_block, end_block);
        self.set_block(body_block);
        self.push_scope();
        self.load_slot(cur_slot);
        self.bind_pattern(pat, &elem, None);
        // cur += 1 (after binding, so `x` sees the pre-increment value).
        self.load_slot(cur_slot);
        self.const_int(&elem, 1);
        self.emit(Inst::IntOpAt {
            ty: elem_id,
            op: IntOp::Add,
            overflow: utiny_ir::v2::OverflowMode::Wrapping,
            source: iter.span.clone(),
        });
        self.store_slot(cur_slot);
        self.lower_block(body);
        self.pop_scope();
        self.jump(test_block);
        self.loop_stack.pop();
        self.set_block(end_block);
    }

    fn iterator_item_ty_of(&self, iter_ty: &Ty) -> Ty {
        match iter_ty {
            Ty::Iter { item, .. } => (**item).clone(),
            Ty::Range { elem, .. } => (**elem).clone(),
            Ty::Vec(e) => (**e).clone(),
            Ty::Ref { inner, mutable, .. } => match inner.as_ref() {
                Ty::Vec(e) | Ty::Slice(e) => Ty::Ref {
                    mutable: *mutable,
                    lifetime: None,
                    inner: Box::new((**e).clone()),
                },
                Ty::Array { elem, .. } => Ty::Ref {
                    mutable: *mutable,
                    lifetime: None,
                    inner: Box::new((**elem).clone()),
                },
                _ => Ty::Infer,
            },
            _ => Ty::Infer,
        }
    }

    // ------------------------------------------------------------------
    // Match lowering with pattern tests
    // ------------------------------------------------------------------

    pub(super) fn lower_match(&mut self, scrutinee: &Expr, arms: &[MatchArm], ty: &Ty) {
        let yields = !matches!(ty, Ty::Unit | Ty::Never);
        let result = if yields {
            let slot = self.new_cell_slot(ty);
            self.alloc_cell(slot);
            Some(slot)
        } else {
            None
        };
        let scrut_ty = self.expr_ty(scrutinee);
        let scrut_slot = self.new_cell_slot(&scrut_ty);
        self.alloc_cell(scrut_slot);
        self.lower_expr(scrutinee);
        self.store_slot(scrut_slot);
        let end_block = self.new_block();
        let mut next_tests: Vec<usize> = Vec::new();
        let mut arm_blocks: Vec<usize> = Vec::new();
        for _ in arms {
            arm_blocks.push(self.new_block());
            next_tests.push(self.new_block());
        }
        let mut fallthrough: Option<usize> = None;
        for (i, arm) in arms.iter().enumerate() {
            if let Some(target) = fallthrough {
                // Move into the next-test block (the previous arm's failed branch
                // already targets it; do NOT overwrite the arm body's terminator).
                self.set_block(target);
            }
            // Test the pattern.
            self.lower_pattern_test(
                &arm.pat,
                scrut_slot,
                &scrut_ty,
                arm_blocks[i],
                next_tests[i],
            );
            fallthrough = Some(next_tests[i]);
            // Arm body.
            self.set_block(arm_blocks[i]);
            self.push_scope();
            self.lower_pattern_bindings(&arm.pat, scrut_slot, &scrut_ty);
            if let Some(guard) = &arm.guard {
                self.lower_expr(guard);
                let guard_ok = self.new_block();
                let guard_fail = next_tests[i];
                self.branch(guard_ok, guard_fail);
                self.set_block(guard_ok);
            }
            let bt = self.expr_ty(&arm.body);
            self.lower_expr(&arm.body);
            if let Some(slot) = result {
                if !matches!(bt, Ty::Unit | Ty::Never) {
                    // Unify arm values with the match result type (int widening, etc.).
                    if bt.is_numeric() || matches!(bt, Ty::Bool | Ty::Char) {
                        self.emit_cast(&bt, ty);
                    }
                    self.store_slot(slot);
                }
            }
            self.pop_scope();
            self.jump(end_block);
        }
        if let Some(target) = fallthrough {
            self.set_block(target);
            // No arm matched: rustc panics; emit a deterministic panic.
            self.emit_panic_str("non-exhaustive match: no arm matched", &scrutinee.span);
            self.jump(end_block);
        }
        self.set_block(end_block);
        if let Some(slot) = result {
            self.load_slot(slot);
        }
    }
}

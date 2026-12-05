use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Indexing
    // ------------------------------------------------------------------

    pub(super) fn lower_index(&mut self, receiver: &Expr, index: &Expr, span: &SourceSpan) {
        let rt = self.expr_ty(receiver);
        let base = peel_ty(&rt);
        if matches!(index.kind, ExprKind::Range { .. }) {
            self.lower_range_index(receiver, index, &rt, span);
            return;
        }
        match &base {
            Ty::Vec(_) | Ty::Slice(_) => {
                let slice_ty = self.ty_id(&base);
                self.lower_slice_value(receiver, &rt);
                let ity = self.expr_ty(index);
                self.lower_expr(index);
                self.emit_cast(&ity, &Ty::Int(super::super::types::IntKind::I64));
                self.emit(Inst::SliceGetAt {
                    slice_ty,
                    source: span.clone(),
                });
            }
            Ty::Array { .. } => {
                let array_ty = self.ty_id(&base);
                self.lower_expr(receiver);
                let ity = self.expr_ty(index);
                self.lower_expr(index);
                self.emit_cast(&ity, &Ty::Int(super::super::types::IntKind::I64));
                self.emit(Inst::IndexArrayAt {
                    ty: array_ty,
                    source: span.clone(),
                });
            }
            Ty::BTreeMap(_, _) | Ty::HashMap(_, _) => {
                let map_ty = self.ty_id(&base);
                self.lower_expr(receiver);
                self.lower_expr(index);
                self.emit(Inst::MapGetAt {
                    map_ty,
                    source: span.clone(),
                });
                // Discard `found`; missing key yields the zero value (rustc would panic).
                let tmp = self.new_cell_slot(&Ty::Bool);
                self.alloc_cell(tmp);
                self.store_slot(tmp);
                self.load_slot(tmp);
                self.emit(Inst::Drop);
            }
            _ => {
                self.lower_expr(receiver);
                self.lower_expr(index);
                self.emit(Inst::Drop);
                self.emit_zero_value(&self.expr_ty(&Expr {
                    kind: ExprKind::Error,
                    span: span.clone(),
                    origin: None,
                }));
            }
        }
    }

    fn lower_range_index(&mut self, receiver: &Expr, index: &Expr, rt: &Ty, span: &SourceSpan) {
        let ExprKind::Range { start, end, .. } = &index.kind else {
            return;
        };
        let base = peel_ty(rt);
        let is_str = matches!(base, Ty::String)
            || matches!(rt, Ty::Ref { inner, .. } if matches!(inner.as_ref(), Ty::Str));
        if is_str {
            self.lower_expr(receiver);
            // Bounds: low..high (default 0..len).
            match start {
                Some(s) => {
                    let sty = self.expr_ty(s);
                    self.lower_expr(s);
                    self.emit_cast(&sty, &Ty::Int(super::super::types::IntKind::I64));
                }
                None => self.const_i64(0),
            }
            match end {
                Some(e) => {
                    let ety = self.expr_ty(e);
                    self.lower_expr(e);
                    self.emit_cast(&ety, &Ty::Int(super::super::types::IntKind::I64));
                }
                None => {
                    self.lower_expr(receiver);
                    self.emit(Inst::StringLen);
                }
            }
            self.emit(Inst::StringSliceAt {
                source: span.clone(),
            });
            return;
        }
        let (slice_base, is_mut) = match rt {
            Ty::Ref { inner, mutable, .. } => ((**inner).clone(), *mutable),
            _ => (base.clone(), false),
        };
        let _ = is_mut;
        let elem = match &slice_base {
            Ty::Vec(e) | Ty::Slice(e) => (**e).clone(),
            Ty::Array { elem, .. } => (**elem).clone(),
            _ => Ty::Infer,
        };
        let slice_ty = self.ty_id(&Ty::Slice(Box::new(elem)));
        let src_slice_ty = self.ty_id(&slice_base);
        let _ = src_slice_ty;
        self.lower_slice_value(receiver, rt);
        match start {
            Some(s) => {
                let sty = self.expr_ty(s);
                self.lower_expr(s);
                self.emit_cast(&sty, &Ty::Int(super::super::types::IntKind::I64));
            }
            None => self.const_i64(0),
        }
        match end {
            Some(e) => {
                let ety = self.expr_ty(e);
                self.lower_expr(e);
                self.emit_cast(&ety, &Ty::Int(super::super::types::IntKind::I64));
            }
            None => {
                self.lower_expr(receiver);
                self.emit(Inst::SliceLen(slice_ty));
            }
        }
        self.emit(Inst::SliceSubAt {
            slice_ty,
            has_max: false,
            source: span.clone(),
        });
    }

    // ------------------------------------------------------------------
    // Control flow
    // ------------------------------------------------------------------

    pub(super) fn lower_if(
        &mut self,
        cond: &Expr,
        then_block: &Block,
        else_branch: Option<&Expr>,
        ty: &Ty,
    ) {
        let yields = !matches!(ty, Ty::Unit | Ty::Never);
        let result = if yields {
            let slot = self.new_cell_slot(ty);
            self.alloc_cell(slot);
            Some(slot)
        } else {
            None
        };
        let then_b = self.new_block();
        let else_b = self.new_block();
        let end_b = self.new_block();
        self.lower_expr(cond);
        self.branch(then_b, else_b);
        self.set_block(then_b);
        self.push_scope();
        let tt = self.lower_block(then_block);
        self.pop_scope();
        if let (Some(slot), Some(_)) = (result, tt) {
            self.store_slot(slot);
        }
        self.jump(end_b);
        self.set_block(else_b);
        if let Some(e) = else_branch {
            self.lower_expr(e);
            if let Some(slot) = result {
                let et = self.expr_ty(e);
                if !matches!(et, Ty::Unit | Ty::Never) {
                    self.store_slot(slot);
                }
            }
        }
        self.jump(end_b);
        self.set_block(end_b);
        if let Some(slot) = result {
            self.load_slot(slot);
        }
    }

    pub(super) fn lower_if_let(
        &mut self,
        pat: &Pattern,
        scrutinee: &Expr,
        then_block: &Block,
        else_branch: Option<&Expr>,
        ty: &Ty,
    ) {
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
        let matched = self.new_block();
        let not_matched = self.new_block();
        let end_b = self.new_block();
        self.lower_pattern_test(pat, scrut_slot, &scrut_ty, matched, not_matched);
        self.set_block(matched);
        self.push_scope();
        self.lower_pattern_bindings(pat, scrut_slot, &scrut_ty);
        let tt = self.lower_block(then_block);
        self.pop_scope();
        if let (Some(slot), Some(_)) = (result, tt) {
            self.store_slot(slot);
        }
        self.jump(end_b);
        self.set_block(not_matched);
        if let Some(e) = else_branch {
            self.lower_expr(e);
            if let Some(slot) = result {
                let et = self.expr_ty(e);
                if !matches!(et, Ty::Unit | Ty::Never) {
                    self.store_slot(slot);
                }
            }
        }
        self.jump(end_b);
        self.set_block(end_b);
        if let Some(slot) = result {
            self.load_slot(slot);
        }
    }

    pub(super) fn lower_while_let(&mut self, pat: &Pattern, scrutinee: &Expr, body: &Block) {
        let test_block = self.new_block();
        let body_block = self.new_block();
        let end_block = self.new_block();
        self.loop_stack.push((test_block, end_block));
        self.jump(test_block);
        self.set_block(test_block);
        let scrut_ty = self.expr_ty(scrutinee);
        let scrut_slot = self.new_cell_slot(&scrut_ty);
        self.alloc_cell(scrut_slot);
        self.lower_expr(scrutinee);
        self.store_slot(scrut_slot);
        self.lower_pattern_test(pat, scrut_slot, &scrut_ty, body_block, end_block);
        self.set_block(body_block);
        self.push_scope();
        self.lower_pattern_bindings(pat, scrut_slot, &scrut_ty);
        self.lower_block(body);
        self.pop_scope();
        self.jump(test_block);
        self.loop_stack.pop();
        self.set_block(end_block);
    }
}

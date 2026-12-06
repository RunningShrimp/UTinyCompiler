use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Handles a general multi-lvalue assignment after the separator comma was consumed.
    pub(super) fn parse_multi_lvalue_assign(&mut self, lhs: Expr, loc: Local) -> Go1Result<()> {
        let mut lhs_items: Vec<(Expr, Local)> = vec![(lhs, loc)];
        loop {
            let next_tok = self.cursor.expect_identifier()?;
            let next_loc = self.lookup_local(next_tok)?;
            let base = Expr {
                span: next_tok.span.clone(),
                ty: Some(next_loc.ty.clone()),
                multi: Vec::new(),
                kind: if next_loc.is_heap_cell {
                    ExprKind::LoadCell {
                        slot: next_loc.slot,
                        ty: next_loc.ty.clone(),
                    }
                } else {
                    ExprKind::Load(next_loc.slot)
                },
            };
            let full_lhs = self.parse_postfix(base)?;
            lhs_items.push((full_lhs, next_loc));
            if !self.cursor.consume(",") {
                break;
            }
        }
        self.cursor.expect("=")?;
        let mut rhs_list = Vec::new();
        loop {
            rhs_list.push(self.parse_expr(1)?);
            if !self.cursor.consume(",") {
                break;
            }
        }
        if rhs_list.len() == 1 && rhs_list[0].multi.len() == lhs_items.len() {
            let r_expr = &rhs_list[0];
            let mut temp_slots = Vec::with_capacity(lhs_items.len());
            for ((l_expr, _), actual_ty) in lhs_items.iter().zip(&r_expr.multi) {
                let lty = l_expr.concrete_ty();
                if actual_ty != &lty {
                    return Err(type_mismatch(
                        self.cursor.file,
                        r_expr.span.clone(),
                        "E-TYPE-ASSIGN",
                        &lty,
                        actual_ty,
                        self.env,
                        "type.assign.exact",
                        "type.assign.exact",
                    ));
                }
                temp_slots.push((self.new_local(&lty, r_expr.span.clone())?, lty));
            }
            self.emit_multi_expr(r_expr)?;
            for (slot, _) in temp_slots.iter().rev() {
                self.emit(InstructionV2::StoreLocal(*slot));
            }
            for ((l_expr, l_loc), (slot, lty)) in lhs_items.iter().zip(temp_slots) {
                let tmp = Expr {
                    span: r_expr.span.clone(),
                    ty: Some(lty),
                    multi: Vec::new(),
                    kind: ExprKind::Load(slot),
                };
                self.store_lvalue(l_expr, &tmp, l_loc)?;
            }
            return Ok(());
        }
        if rhs_list.len() != lhs_items.len() {
            return Err(go1_error(
                self.cursor.file,
                rhs_list[0].span.clone(),
                "E-TYPE-ASSIGN",
                "type_check",
                format!(
                    "assignment count mismatch: {} targets but {} values",
                    lhs_items.len(),
                    rhs_list.len()
                ),
            ));
        }
        let mut temp_loads = Vec::with_capacity(lhs_items.len());
        for ((l_expr, _), r_expr) in lhs_items.iter().zip(&rhs_list) {
            let lty = l_expr.concrete_ty();
            self.check_assignable(r_expr, &lty, None, "E-TYPE-ASSIGN")?;
            let slot = self.new_local(&lty, r_expr.span.clone())?;
            self.emit_expr(r_expr, &lty)?;
            self.emit(InstructionV2::StoreLocal(slot));
            temp_loads.push(Expr {
                span: r_expr.span.clone(),
                ty: Some(lty),
                multi: Vec::new(),
                kind: ExprKind::Load(slot),
            });
        }
        for ((l_expr, l_loc), tmp) in lhs_items.iter().zip(&temp_loads) {
            self.store_lvalue(l_expr, tmp, l_loc)?;
        }
        Ok(())
    }

    /// Handles a plain `=` assignment.
    pub(super) fn parse_plain_assign_stmt(
        &mut self,
        first: &Token<'a>,
        lhs: &Expr,
        loc: &Local,
    ) -> Go1Result<()> {
        self.cursor.expect("=")?;
        let rhs = self.parse_expr(1)?;
        let is_bare_local = matches!(lhs.kind, ExprKind::Load(_) | ExprKind::LoadCell { .. });
        if is_bare_local {
            let rhs_is_nil = matches!(rhs.kind, ExprKind::Const(ConstValue::Nil));
            self.set_slot_nil(
                loc.slot,
                rhs_is_nil,
                if rhs_is_nil {
                    Some(rhs.span.clone())
                } else {
                    None
                },
            );
            self.set_slot_closed(loc.slot, false, None);
        } else {
            self.mark_local_read(first.text);
        }
        self.store_lvalue(lhs, &rhs, loc)
    }
}

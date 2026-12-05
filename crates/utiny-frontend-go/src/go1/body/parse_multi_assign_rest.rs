use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_multi_assign_rest(
        &mut self,
        mut targets: Vec<Option<&'a Token<'a>>>,
    ) -> Go1Result<()> {
        loop {
            if self.cursor.consume("_") {
                targets.push(None);
            } else {
                targets.push(Some(self.cursor.expect_identifier()?));
            }
            if !self.cursor.consume(",") {
                break;
            }
        }
        let is_short = self.cursor.consume(":=");
        if !is_short {
            self.cursor.expect("=")?;
        }
        let mut rhs = self.parse_expr(1)?;
        if self.cursor.consume(",") {
            let mut rhs_list = vec![rhs];
            loop {
                rhs_list.push(self.parse_expr(1)?);
                if !self.cursor.consume(",") {
                    break;
                }
            }
            if rhs_list.len() != targets.len() {
                return Err(go1_error(
                    self.cursor.file,
                    rhs_list[0].span.clone(),
                    "E-TYPE-ASSIGN",
                    "type_check",
                    format!(
                        "assignment count mismatch: {} variables but {} values",
                        targets.len(),
                        rhs_list.len()
                    ),
                ));
            }
            // Evaluate all RHS expressions into temp slots before mutating any LHS (handles swaps like `a, b = b, a%b`)
            let mut temp_slots: Vec<(usize, GoType)> = Vec::with_capacity(targets.len());
            for (target, rexpr) in targets.iter().zip(&rhs_list) {
                let target_ty = match target {
                    None => self.resolve_expr_type(rexpr, None)?,
                    Some(tok) if is_short => {
                        if let Some(existing) = self.scopes.last().and_then(|s| s.get(tok.text)) {
                            let existing_ty = existing.ty.clone();
                            self.check_assignable(rexpr, &existing_ty, None, "E-TYPE-ASSIGN")?;
                            existing_ty
                        } else {
                            self.resolve_expr_type(rexpr, None)?
                        }
                    }
                    Some(tok) => {
                        let loc = self.lookup_local(tok)?;
                        self.check_assignable(rexpr, &loc.ty, None, "E-TYPE-ASSIGN")?;
                        loc.ty
                    }
                };
                let slot = self.new_local(&target_ty, rexpr.span.clone())?;
                self.emit_expr(rexpr, &target_ty)?;
                self.emit(InstructionV2::StoreLocal(slot));
                temp_slots.push((slot, target_ty));
            }
            for (target, (slot, rty)) in targets.iter().zip(temp_slots) {
                match target {
                    None => {}
                    Some(tok) if is_short => {
                        self.emit(InstructionV2::LoadLocal(slot));
                        if let Some(existing) =
                            self.scopes.last().and_then(|s| s.get(tok.text)).cloned()
                        {
                            self.store_existing_local_from_stack(&existing, &tok.span)?;
                        } else {
                            self.store_new_local_from_stack(tok, rty)?;
                        }
                    }
                    Some(tok) => {
                        let loc = self.lookup_local(tok)?;
                        self.emit(InstructionV2::LoadLocal(slot));
                        self.store_existing_local_from_stack(&loc, &tok.span)?;
                    }
                }
            }
            return Ok(());
        }
        // Support comma-ok map lookup `v, ok := m[k]` and type assertion `v, ok := x.(T)`
        let mut rhs_types = rhs.multi.clone();
        if rhs_types.is_empty() && targets.len() == 2 {
            match &mut rhs.kind {
                ExprKind::MapIndex { map_ty, .. } => {
                    let GoType::Map(_, val_ty) = self.env.underlying(map_ty).clone() else {
                        unreachable!()
                    };
                    rhs_types = vec![*val_ty, GoType::Bool];
                }
                ExprKind::TypeAssert {
                    target_ty, checked, ..
                } => {
                    *checked = true;
                    rhs_types = vec![target_ty.clone(), GoType::Bool];
                }
                ExprKind::ChanRecv {
                    chan_ty, checked, ..
                } => {
                    let GoType::Chan(elem, _) = self.env.underlying(chan_ty).clone() else {
                        unreachable!()
                    };
                    *checked = true;
                    rhs_types = vec![*elem, GoType::Bool];
                }
                _ => {}
            }
        }
        if rhs_types.len() != targets.len() {
            return Err(go1_error(
                self.cursor.file,
                rhs.span,
                "E-TYPE-ASSIGN",
                "type_check",
                format!(
                    "assignment count mismatch: {} variables but {} values",
                    targets.len(),
                    rhs_types.len().max(1)
                ),
            ));
        }
        self.emit_multi_expr(&rhs)?;
        for (target, rty) in targets.iter().zip(&rhs_types).rev() {
            match target {
                None => self.emit(InstructionV2::Drop),
                Some(tok) if is_short => {
                    self.store_new_local_from_stack(tok, rty.clone())?;
                }
                Some(tok) => {
                    let loc = self.lookup_local(tok)?;
                    if loc.ty != *rty {
                        return Err(type_mismatch(
                            self.cursor.file,
                            tok.span.clone(),
                            "E-TYPE-ASSIGN",
                            &loc.ty,
                            rty,
                            self.env,
                            "go1/0.2.assign.exact-type",
                            "type.assign.exact",
                        ));
                    }
                    self.store_existing_local_from_stack(&loc, &tok.span)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn store_new_local_from_stack(
        &mut self,
        tok: &Token<'a>,
        ty: GoType,
    ) -> Go1Result<()> {
        if self.escaped.contains(tok.text) {
            let tmp = self.new_local(&ty, tok.span.clone())?;
            self.emit(InstructionV2::StoreLocal(tmp));
            let ptr_ty = GoType::Pointer(Box::new(ty.clone()));
            let ptr_ir = self.env.intern_ir(&ptr_ty);
            let cell_slot = self.new_local(&ptr_ty, tok.span.clone())?;
            let sp = self.span(&tok.span);
            self.emit(InstructionV2::HeapAllocAt {
                ptr_ty: ptr_ir,
                count_on_stack: false,
                source: sp.clone(),
            });
            self.emit(InstructionV2::StoreLocal(cell_slot));
            self.emit(InstructionV2::LoadLocal(cell_slot));
            self.emit(InstructionV2::LoadLocal(tmp));
            self.emit(InstructionV2::StorePtrAt {
                ptr_ty: ptr_ir,
                volatile: false,
                atomic: false,
                source: sp,
            });
            self.register_local_with_escape(tok, cell_slot, ty, true)
        } else {
            let slot = self.new_local(&ty, tok.span.clone())?;
            self.emit(InstructionV2::StoreLocal(slot));
            self.register_local_with_escape(tok, slot, ty, false)
        }
    }

    pub(super) fn store_existing_local_from_stack(
        &mut self,
        loc: &Local,
        span: &Range<usize>,
    ) -> Go1Result<()> {
        if loc.is_heap_cell {
            let tmp = self.new_local(&loc.ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(tmp));
            let ptr_ty = GoType::Pointer(Box::new(loc.ty.clone()));
            let ptr_ir = self.env.intern_ir(&ptr_ty);
            self.emit(InstructionV2::LoadLocal(loc.slot));
            self.emit(InstructionV2::LoadLocal(tmp));
            self.emit(InstructionV2::StorePtrAt {
                ptr_ty: ptr_ir,
                volatile: false,
                atomic: false,
                source: self.span(span),
            });
        } else {
            self.emit(InstructionV2::StoreLocal(loc.slot));
        }
        Ok(())
    }

    pub(super) fn parse_var(&mut self) -> Go1Result<()> {
        self.cursor.expect("var")?;
        if self.cursor.consume("(") {
            while !self.cursor.consume(")") {
                if self.cursor.consume(";") {
                    continue;
                }
                self.parse_single_var_spec()?;
                let _ = self.cursor.consume(";");
            }
            return Ok(());
        }
        self.parse_single_var_spec()
    }
}

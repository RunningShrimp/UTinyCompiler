use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_switch(&mut self) -> Go1Result<bool> {
        let sw_tok = self.cursor.tokens.next().expect("switch");
        let is_type_switch = self
            .cursor
            .tokens
            .as_slice()
            .iter()
            .take_while(|t| t.text != "{")
            .any(|t| t.text == "type");
        if !is_type_switch {
            return self.parse_value_switch(sw_tok);
        }
        self.scopes.push(BTreeMap::new());
        self.local_consts.push(BTreeMap::new());
        let bind_var = if matches!(
            self.cursor.tokens.as_slice(),
            [name, op, ..] if is_identifier(name.text) && op.text == ":="
        ) {
            let name = self.cursor.expect_identifier()?;
            self.cursor.expect(":=")?;
            Some(name)
        } else {
            None
        };
        let scrut = self.parse_type_switch_scrutinee()?;
        let scrut_ty = scrut.concrete_ty();
        if !matches!(self.env.underlying(&scrut_ty), GoType::Interface(_)) {
            return Err(go1_error(
                self.cursor.file,
                scrut.span,
                "E-TYPE-TYPE-ASSERT",
                "type_check",
                format!(
                    "cannot type switch on non-interface value of type {}",
                    self.env.display_name(&scrut_ty)
                ),
            ));
        }
        let scrut_slot = self.new_local(&scrut_ty, scrut.span.clone())?;
        self.emit_expr(&scrut, &scrut_ty)?;
        self.emit(InstructionV2::StoreLocal(scrut_slot));
        let scrut_ir = self.env.intern_ir(&scrut_ty);

        self.cursor.expect("{")?;
        let mut has_default = false;
        let mut all_term = true;
        let mut join_ends: Vec<usize> = Vec::new();

        while !self.cursor.consume("}") {
            if self.cursor.consume(";") {
                continue;
            }
            if self.cursor.consume("case") {
                let mut case_types: Vec<Option<GoType>> = Vec::new();
                loop {
                    if self.cursor.consume("nil") {
                        case_types.push(None);
                    } else {
                        case_types.push(Some(self.cursor.expect_type(self.env)?));
                    }
                    if !self.cursor.consume(",") {
                        break;
                    }
                }
                self.cursor.expect(":")?;
                let case_span = self
                    .cursor
                    .peek()
                    .map(|t| t.span.clone())
                    .unwrap_or(sw_tok.span.clone());
                let body_blk = self.current_block.map(|_| self.new_block());
                let next_blk = self.current_block.map(|_| self.new_block());
                let mut single_val_slot: Option<(usize, GoType)> = None;

                if case_types.len() == 1 {
                    match &case_types[0] {
                        None => {
                            let i64_id = self.env.table.i64_id();
                            self.emit(InstructionV2::LoadLocal(scrut_slot));
                            self.emit(InstructionV2::InterfaceTypeId(scrut_ir));
                            self.emit(InstructionV2::ConstInt {
                                ty: i64_id,
                                bits: 0,
                            });
                            self.emit(InstructionV2::CompareAt {
                                ty: i64_id,
                                op: CompareOpV2::Eq,
                                source: self.span(&case_span),
                            });
                            if let (Some(b), Some(n)) = (body_blk, next_blk) {
                                self.end_block(TerminatorV2::Branch {
                                    if_true: b,
                                    if_false: n,
                                });
                            }
                        }
                        Some(ty) => {
                            let target_ir = self.env.intern_ir(ty);
                            let vslot = self.new_local(ty, case_span.clone())?;
                            let ok_slot = self.new_local(&GoType::Bool, case_span.clone())?;
                            self.emit(InstructionV2::LoadLocal(scrut_slot));
                            self.emit(InstructionV2::TypeAssertAt {
                                src_iface_ty: scrut_ir,
                                target_ty: target_ir,
                                checked: true,
                                source: self.span(&case_span),
                            });
                            self.emit(InstructionV2::StoreLocal(ok_slot));
                            self.emit(InstructionV2::StoreLocal(vslot));
                            self.emit(InstructionV2::LoadLocal(ok_slot));
                            if let (Some(b), Some(n)) = (body_blk, next_blk) {
                                self.end_block(TerminatorV2::Branch {
                                    if_true: b,
                                    if_false: n,
                                });
                            }
                            single_val_slot = Some((vslot, ty.clone()));
                        }
                    }
                } else {
                    for ct in &case_types {
                        let try_next = self.current_block.map(|_| self.new_block());
                        match ct {
                            None => {
                                let i64_id = self.env.table.i64_id();
                                self.emit(InstructionV2::LoadLocal(scrut_slot));
                                self.emit(InstructionV2::InterfaceTypeId(scrut_ir));
                                self.emit(InstructionV2::ConstInt {
                                    ty: i64_id,
                                    bits: 0,
                                });
                                self.emit(InstructionV2::CompareAt {
                                    ty: i64_id,
                                    op: CompareOpV2::Eq,
                                    source: self.span(&case_span),
                                });
                            }
                            Some(ty) => {
                                let target_ir = self.env.intern_ir(ty);
                                let ok_slot = self.new_local(&GoType::Bool, case_span.clone())?;
                                self.emit(InstructionV2::LoadLocal(scrut_slot));
                                self.emit(InstructionV2::TypeAssertAt {
                                    src_iface_ty: scrut_ir,
                                    target_ty: target_ir,
                                    checked: true,
                                    source: self.span(&case_span),
                                });
                                self.emit(InstructionV2::StoreLocal(ok_slot));
                                self.emit(InstructionV2::Drop);
                                self.emit(InstructionV2::LoadLocal(ok_slot));
                            }
                        }
                        if let (Some(b), Some(tn)) = (body_blk, try_next) {
                            self.end_block(TerminatorV2::Branch {
                                if_true: b,
                                if_false: tn,
                            });
                        }
                        self.current_block = try_next;
                    }
                    self.jump_to(next_blk);
                }

                self.current_block = body_blk;
                self.scopes.push(BTreeMap::new());
                self.local_consts.push(BTreeMap::new());
                if let Some(bv) = bind_var {
                    if let Some((vslot, vty)) = single_val_slot {
                        self.register_local(bv, vslot, vty)?;
                    } else {
                        self.register_local(bv, scrut_slot, scrut_ty.clone())?;
                    }
                }
                let mut case_term = false;
                while self
                    .cursor
                    .peek()
                    .is_some_and(|t| !matches!(t.text, "case" | "default" | "}"))
                {
                    if self.cursor.consume(";") {
                        continue;
                    }
                    case_term = self.parse_statement()?;
                    let _ = self.cursor.consume(";");
                }
                self.scopes.pop();
                self.local_consts.pop();
                all_term &= case_term;
                if let Some(end_blk) = self.current_block.take() {
                    join_ends.push(end_blk);
                }
                self.current_block = next_blk;
            } else if self.cursor.consume("default") {
                self.cursor.expect(":")?;
                has_default = true;
                self.scopes.push(BTreeMap::new());
                self.local_consts.push(BTreeMap::new());
                if let Some(bv) = bind_var {
                    self.register_local(bv, scrut_slot, scrut_ty.clone())?;
                }
                let mut def_term = false;
                while self
                    .cursor
                    .peek()
                    .is_some_and(|t| !matches!(t.text, "case" | "default" | "}"))
                {
                    if self.cursor.consume(";") {
                        continue;
                    }
                    def_term = self.parse_statement()?;
                    let _ = self.cursor.consume(";");
                }
                self.scopes.pop();
                self.local_consts.pop();
                all_term &= def_term;
                if let Some(end_blk) = self.current_block.take() {
                    join_ends.push(end_blk);
                }
            } else {
                return Err(self.cursor.error("expected 'case' or 'default' in switch"));
            }
        }
        if let Some(fall_blk) = self.current_block.take() {
            join_ends.push(fall_blk);
        }
        self.scopes.pop();
        self.local_consts.pop();
        if !join_ends.is_empty() {
            let join = self.new_block();
            for b in join_ends {
                self.blocks[b].terminator = TerminatorV2::Jump { target: join };
            }
            self.current_block = Some(join);
        }
        Ok(has_default && all_term)
    }

    fn parse_type_switch_scrutinee(&mut self) -> Go1Result<Expr> {
        let mut expr = self.parse_primary()?;
        loop {
            if matches!(
                self.cursor.tokens.as_slice(),
                [dot, lp, ty_kw, rp, ..]
                    if dot.text == "." && lp.text == "(" && ty_kw.text == "type" && rp.text == ")"
            ) {
                self.cursor.tokens.next();
                self.cursor.tokens.next();
                self.cursor.tokens.next();
                self.cursor.tokens.next();
                return Ok(expr);
            }
            let before = self.cursor.tokens.len();
            expr = self.parse_postfix_step(expr)?;
            if self.cursor.tokens.len() == before {
                return Err(self.cursor.error("expected '.(type)' in type switch"));
            }
        }
    }
}

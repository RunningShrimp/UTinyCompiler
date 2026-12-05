use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_return(&mut self) -> Go1Result<()> {
        let kw = self.cursor.peek().expect("return");
        self.cursor.expect("return")?;
        let empty = self
            .cursor
            .peek()
            .is_none_or(|t| matches!(t.text, "}" | ";"));
        if empty {
            if !self.results.is_empty() {
                if self.named_results.len() == self.results.len() {
                    if self.has_defer {
                        let src = self.span(&kw.span);
                        self.emit(InstructionV2::DeferRun { source: src });
                    }
                    self.emit_named_or_zero_return(&kw.span);
                    return Ok(());
                }
                return Err(go1_error(
                    self.cursor.file,
                    kw.span.clone(),
                    "E-TYPE-RETURN",
                    "type_check",
                    "not enough return values",
                ));
            }
            if self.has_defer {
                let src = self.span(&kw.span);
                self.emit(InstructionV2::DeferRun { source: src });
            }
            self.end_block(TerminatorV2::Return { count: 0 });
            return Ok(());
        }
        let mut exprs = vec![self.parse_expr(1)?];
        while self.cursor.consume(",") {
            exprs.push(self.parse_expr(1)?);
        }
        if exprs.len() == 1 && !exprs[0].multi.is_empty() {
            if exprs[0].multi.len() != self.results.len() {
                return Err(go1_error(
                    self.cursor.file,
                    exprs[0].span.clone(),
                    "E-TYPE-RETURN",
                    "type_check",
                    "return value count mismatch",
                ));
            }
            for (actual, expected) in exprs[0].multi.iter().zip(self.results) {
                if actual != expected {
                    return Err(type_mismatch(
                        self.cursor.file,
                        exprs[0].span.clone(),
                        "E-TYPE-RETURN",
                        expected,
                        actual,
                        self.env,
                        "go1/0.2.return.exact-type",
                        "type.return.exact",
                    ));
                }
            }
            self.emit_multi_expr(&exprs[0])?;
            if self.has_defer {
                let mut temp_slots = Vec::with_capacity(self.results.len());
                for rty in self.results.iter().rev() {
                    let s = self.new_local(rty, kw.span.clone())?;
                    self.emit(InstructionV2::StoreLocal(s));
                    temp_slots.push(s);
                }
                temp_slots.reverse();
                if self.named_results.len() == self.results.len() {
                    let names = self.named_results.clone();
                    for (n, s) in names.iter().zip(&temp_slots) {
                        if let Some(loc) = self.find_local(n) {
                            self.emit(InstructionV2::LoadLocal(*s));
                            self.store_existing_local_from_stack(&loc, &kw.span)?;
                        }
                    }
                    let src = self.span(&kw.span);
                    self.emit(InstructionV2::DeferRun { source: src });
                    self.emit_named_or_zero_return(&kw.span);
                    return Ok(());
                }
                let src = self.span(&kw.span);
                self.emit(InstructionV2::DeferRun { source: src });
                for s in temp_slots {
                    self.emit(InstructionV2::LoadLocal(s));
                }
            }
            self.end_block(TerminatorV2::Return {
                count: self.results.len(),
            });
            return Ok(());
        }
        if exprs.len() != self.results.len() {
            return Err(go1_error(
                self.cursor.file,
                kw.span.clone(),
                "E-TYPE-RETURN",
                "type_check",
                format!(
                    "expected {} return values, found {}",
                    self.results.len(),
                    exprs.len()
                ),
            ));
        }
        let resolved_exprs: Vec<Expr> = exprs
            .into_iter()
            .zip(self.results)
            .map(|(e, expected)| self.resolve_generic_func_ref(e, expected))
            .collect::<Go1Result<Vec<_>>>()?;
        if self.has_defer {
            let mut temp_slots = Vec::with_capacity(resolved_exprs.len());
            for (idx, (expr, expected)) in resolved_exprs.iter().zip(self.results).enumerate() {
                if let Err(mut err) = self.check_assignable(expr, expected, None, "E-TYPE-RETURN") {
                    err.anchor = Some(format!("fn:{}/return:{idx}", self.function));
                    if self.in_recovery_mode() {
                        self.push_diag(err);
                        continue;
                    }
                    return Err(err);
                }
                self.emit_expr(expr, expected)?;
                let slot = self.new_local(expected, expr.span.clone())?;
                self.emit(InstructionV2::StoreLocal(slot));
                temp_slots.push(slot);
            }
            if self.named_results.len() == self.results.len() {
                let names = self.named_results.clone();
                for (n, s) in names.iter().zip(&temp_slots) {
                    if let Some(loc) = self.find_local(n) {
                        self.emit(InstructionV2::LoadLocal(*s));
                        self.store_existing_local_from_stack(&loc, &kw.span)?;
                    }
                }
                let src = self.span(&kw.span);
                self.emit(InstructionV2::DeferRun { source: src });
                self.emit_named_or_zero_return(&kw.span);
                return Ok(());
            }
            let src = self.span(&kw.span);
            self.emit(InstructionV2::DeferRun { source: src });
            for slot in temp_slots {
                self.emit(InstructionV2::LoadLocal(slot));
            }
            self.end_block(TerminatorV2::Return {
                count: self.results.len(),
            });
            return Ok(());
        }
        let need_spill =
            self.current_block.is_some() && resolved_exprs.iter().skip(1).any(Expr::can_branch);
        if need_spill {
            let mut slots = Vec::with_capacity(resolved_exprs.len());
            for (idx, (expr, expected)) in resolved_exprs.iter().zip(self.results).enumerate() {
                if let Err(mut err) = self.check_assignable(expr, expected, None, "E-TYPE-RETURN") {
                    err.anchor = Some(format!("fn:{}/return:{idx}", self.function));
                    if self.in_recovery_mode() {
                        self.push_diag(err);
                        continue;
                    }
                    return Err(err);
                }
                self.emit_expr(expr, expected)?;
                let slot = self.new_local(expected, expr.span.clone())?;
                self.emit(InstructionV2::StoreLocal(slot));
                slots.push(slot);
            }
            for slot in slots {
                self.emit(InstructionV2::LoadLocal(slot));
            }
        } else {
            for (idx, (expr, expected)) in resolved_exprs.iter().zip(self.results).enumerate() {
                if let Err(mut err) = self.check_assignable(expr, expected, None, "E-TYPE-RETURN") {
                    err.anchor = Some(format!("fn:{}/return:{idx}", self.function));
                    if self.in_recovery_mode() {
                        self.push_diag(err);
                        continue;
                    }
                    return Err(err);
                }
                self.emit_expr(expr, expected)?;
            }
        }
        self.end_block(TerminatorV2::Return {
            count: self.results.len(),
        });
        Ok(())
    }

    pub(super) fn parse_if(&mut self) -> Go1Result<bool> {
        self.cursor.expect("if")?;
        // Detect optional Go init statement `if v, ok := m[k]; ok { ... }` before `{`
        let has_init = {
            let mut depth = 0usize;
            let mut found_semi = false;
            for t in self.cursor.tokens.as_slice() {
                if depth == 0 && t.text == "{" {
                    break;
                }
                if depth == 0 && t.text == ";" {
                    found_semi = true;
                    break;
                }
                match t.text {
                    "(" | "[" | "{" => depth += 1,
                    ")" | "]" | "}" => depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
            found_semi
        };
        if has_init {
            self.scopes.push(BTreeMap::new());
            self.local_consts.push(BTreeMap::new());
            let _ = self.parse_statement()?;
            self.cursor.expect(";")?;
        }
        let cond = self.parse_expr(1)?;
        self.check_assignable(&cond, &GoType::Bool, None, "E-TYPE-OPERATOR")?;
        if self.in_recovery_mode() {
            if let ExprKind::Const(ConstValue::Bool(b)) = cond.kind {
                let mut w = Diagnostic::warning_with_span(
                    "W-CONST-CONDITION",
                    "type_check",
                    format!("`if` condition is always {b}"),
                    self.span(&cond.span),
                    "simplify the branch or replace the constant condition with a runtime check",
                );
                w.anchor = Some(format!(
                    "fn:{}/const_cond:{}",
                    self.function, cond.span.start
                ));
                self.push_warning(w);
            }
        }
        let (then_blk, else_blk) = self.branch_on(&cond)?;
        let pre_state = self.snapshot_nil_closed();
        self.current_block = then_blk;
        let then_term = self.parse_block()?;
        let then_end = self.current_block;
        let then_state = self.snapshot_nil_closed();
        self.restore_nil_closed(&pre_state);
        self.current_block = else_blk;
        let else_term = if self.cursor.consume("else") {
            if self.cursor.peek().is_some_and(|t| t.text == "if") {
                self.parse_if()?
            } else {
                self.parse_block()?
            }
        } else {
            false
        };
        let else_state = self.snapshot_nil_closed();
        self.merge_nil_closed(&then_state, &else_state, then_term, else_term);
        if let (Some(te), Some(ee)) = (then_end, self.current_block) {
            let join = self.new_block();
            self.blocks[te].terminator = TerminatorV2::Jump { target: join };
            self.blocks[ee].terminator = TerminatorV2::Jump { target: join };
            self.current_block = Some(join);
        } else {
            self.current_block = self.current_block.or(then_end);
        }
        if has_init {
            self.scopes.pop();
            self.local_consts.pop();
        }
        Ok(then_term && else_term)
    }
}

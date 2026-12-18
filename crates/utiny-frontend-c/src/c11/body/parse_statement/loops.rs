use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lowers `do { ... } while (cond);`. The dispatch consumed the `do`.
    pub(super) fn parse_do_while_statement(&mut self) -> C11Result<bool> {
        let body_blk = self.new_reachable_block();
        let cond_blk = self.new_reachable_block();
        self.jump(body_blk);
        self.loops.push(LoopCtx {
            is_switch: false,
            continue_block: cond_blk,
            breaks: Vec::new(),
            has_break: false,
        });
        self.current = body_blk;
        self.parse_statement()?;
        self.jump(cond_blk);
        self.current = cond_blk;
        self.expect_kw("while")?;
        self.expect_sym("(")?;
        let cond = self.parse_expr()?;
        self.expect_sym(")")?;
        self.expect_sym(";")?;
        self.lower_condition(&cond)?;
        let (yes, mut exit) = self.branch();
        if let (Some(y), Some(b)) = (yes, body_blk) {
            self.blocks[y].terminator = TerminatorV2::Jump { target: b };
        }
        let ctx = self.loops.pop().expect("loop ctx");
        if !ctx.breaks.is_empty() {
            let target = *exit.get_or_insert_with(|| self.new_block());
            for b in ctx.breaks {
                self.blocks[b].terminator = TerminatorV2::Jump { target };
            }
        }
        self.current = exit;
        Ok(false)
    }

    /// Lowers `while (cond) body`. The dispatch consumed the `while`.
    pub(super) fn parse_while_statement(&mut self) -> C11Result<bool> {
        self.expect_sym("(")?;
        let cond = self.parse_expr()?;
        self.expect_sym(")")?;
        // Idiomatic `while (1)` / `while (true)` is exempt; warn only on always-false `while (0)`
        if self.in_recovery_mode() && cond.const_int_value(self.env) == Some(0) {
            let mut w = Diagnostic::warning_with_span(
                "W-CONST-CONDITION",
                "type_check",
                "`while` condition is always false",
                self.span(&cond.span()),
                "remove the dead loop or fix the loop condition",
            );
            w.anchor = Some(format!(
                "fn:{}/const_cond:{}",
                self.function,
                cond.span().start
            ));
            self.push_warning(w);
        }
        let always_true = cond.const_int_value(self.env).is_some_and(|v| v != 0);
        let head = self.new_reachable_block();
        self.jump(head);
        self.current = head;
        self.lower_condition(&cond)?;
        let (body_blk, mut exit) = self.branch();
        self.loops.push(LoopCtx {
            is_switch: false,
            continue_block: head,
            breaks: Vec::new(),
            has_break: false,
        });
        self.current = body_blk;
        self.parse_statement()?;
        self.jump(head);
        let ctx = self.loops.pop().expect("loop ctx");
        if !ctx.breaks.is_empty() {
            let target = *exit.get_or_insert_with(|| self.new_block());
            for b in ctx.breaks {
                self.blocks[b].terminator = TerminatorV2::Jump { target };
            }
        }
        if always_true && !ctx.has_break {
            self.current = None;
            return Ok(true);
        }
        self.current = exit;
        Ok(false)
    }

    /// Lowers `for (init; cond; post) body`. The dispatch consumed the `for`.
    pub(super) fn parse_for_statement(&mut self) -> C11Result<bool> {
        self.scopes.push(BTreeMap::new());
        self.emit(InstructionV2::ScopeEnter);
        self.expect_sym("(")?;
        if !self.peek_sym(";") {
            if is_type_specifier_start(self.peek(), self.env) {
                self.parse_local_decl()?;
            } else {
                let init_expr = self.parse_expr()?;
                let t = self.lower_expr(&init_expr)?;
                if t != C11Type::Void {
                    self.emit(InstructionV2::Drop);
                }
            }
        }
        self.expect_sym(";")?;
        let head = self.new_reachable_block();
        self.jump(head);
        self.current = head;
        let cond = if self.peek_sym(";") {
            None
        } else {
            Some(self.parse_expr()?)
        };
        self.expect_sym(";")?;
        let (body_blk, mut exit) = if let Some(ref c) = cond {
            self.lower_condition(c)?;
            self.branch()
        } else {
            (head, None)
        };
        let post_expr = if self.peek_sym(")") {
            None
        } else {
            Some(self.parse_expr()?)
        };
        self.expect_sym(")")?;
        let cont = if let Some(ref pe) = post_expr {
            let post_blk = head.map(|_| self.new_block());
            self.current = post_blk;
            let t = self.lower_expr(pe)?;
            if t != C11Type::Void {
                self.emit(InstructionV2::Drop);
            }
            self.jump(head);
            post_blk
        } else {
            head
        };
        self.loops.push(LoopCtx {
            is_switch: false,
            continue_block: cont,
            breaks: Vec::new(),
            has_break: false,
        });
        self.current = body_blk;
        self.parse_statement()?;
        self.jump(cont);
        let ctx = self.loops.pop().expect("loop ctx");
        if !ctx.breaks.is_empty() {
            let target = *exit.get_or_insert_with(|| self.new_block());
            for b in ctx.breaks {
                self.blocks[b].terminator = TerminatorV2::Jump { target };
            }
        }
        self.current = exit;
        self.emit(InstructionV2::ScopeExit);
        if let Some(popped) = self.scopes.pop() {
            self.check_unused_scope(&popped);
        }
        Ok(cond.is_none() && !ctx.has_break)
    }
}

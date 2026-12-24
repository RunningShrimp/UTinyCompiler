use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lowers `do { ... } while (cond);`. The dispatch consumed the `do`.
    pub(super) fn parse_do_while_statement(&mut self) -> C11Result<bool> {
        let loop_span = self.tokens[self.index - 1].span.clone();
        let entry_dead = self.const_dead;
        let body_blk = self.new_reachable_block();
        let mut cond_blk = self.new_reachable_block();
        self.jump(body_blk);
        let control = self.do_while_control_range();
        self.loops.push(LoopCtx {
            is_switch: false,
            continue_block: cond_blk,
            breaks: Vec::new(),
            break_inits: Vec::new(),
            continue_inits: Vec::new(),
            break_flows: Vec::new(),
            continue_flows: Vec::new(),
            has_break: false,
            carry: self.loop_carry(control),
            ..LoopCtx::default()
        });
        self.clear_value_facts();
        let pre_flow = self.flow_truthy.clone();
        self.current = body_blk;
        let body_term = self.parse_substatement()?;
        let body_restored = self.flow_restored_fallthrough;
        // A label inside the body can restore reachability to a `do` that
        // started dead (e.g. `goto inside; do { ... inside: ... } while (x);`,
        // fs/namei.c). The condition then has a live reaching path too, so it
        // needs a real block and live state updates (`&adata`).
        if body_restored && cond_blk.is_none() && self.current.is_some() {
            cond_blk = Some(self.new_block());
        }
        if body_restored && self.const_dead > 0 {
            self.const_dead = 0;
        }
        self.jump(cond_blk);
        self.current = cond_blk;
        self.expect_kw("while")?;
        self.expect_sym("(")?;
        let cond = self.parse_expr()?;
        self.expect_sym(")")?;
        self.expect_sym(";")?;
        let always_true = self.const_int_value_scoped(&cond).is_some_and(|v| v != 0);
        self.lower_loop_control(|this| this.lower_condition(&cond))?;
        let (yes, mut exit) = self.branch();
        if let (Some(y), Some(b)) = (yes, body_blk) {
            self.blocks[y].terminator = TerminatorV2::Jump { target: b };
        }
        let ctx = self.loops.pop().expect("loop ctx");
        self.finish_loop_flow(&pre_flow, &ctx.break_flows, &ctx.continue_flows);
        let had_break = ctx.has_break || !ctx.breaks.is_empty();
        self.flow_restored_fallthrough = body_restored && (!always_true || had_break);
        if !ctx.breaks.is_empty() {
            let target = *exit.get_or_insert_with(|| self.new_block());
            for &b in &ctx.breaks {
                self.blocks[b].terminator = TerminatorV2::Jump { target };
            }
        }
        self.merge_loop_exit(&ctx, false, !always_true, &loop_span);
        self.const_dead = entry_dead;
        if (always_true || body_term) && !had_break {
            self.current = exit;
            self.emit_unreachable_return_terminator(&loop_span)?;
            return Ok(true);
        }
        self.current = exit;
        Ok(false)
    }

    /// Lowers `while (cond) body`. The dispatch consumed the `while`.
    pub(super) fn parse_while_statement(&mut self) -> C11Result<bool> {
        let loop_span = self.tokens[self.index - 1].span.clone();
        let ctrl_start = self.index;
        self.expect_sym("(")?;
        let cond = self.parse_expr()?;
        self.expect_sym(")")?;
        let ctrl_end = self.index;
        // Idiomatic `while (1)` / `while (true)` is exempt; warn only on always-false `while (0)`
        if self.in_recovery_mode() && self.const_int_value_scoped(&cond) == Some(0) {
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
        let always_true = self.const_int_value_scoped(&cond).is_some_and(|v| v != 0);
        let head = self.new_reachable_block();
        self.jump(head);
        self.current = head;
        self.lower_loop_control(|this| this.lower_condition(&cond))?;
        let (body_blk, mut exit) = self.branch();
        self.loops.push(LoopCtx {
            is_switch: false,
            continue_block: head,
            breaks: Vec::new(),
            break_inits: Vec::new(),
            continue_inits: Vec::new(),
            break_flows: Vec::new(),
            continue_flows: Vec::new(),
            has_break: false,
            carry: self.loop_carry(Some((ctrl_start, ctrl_end))),
            ..LoopCtx::default()
        });
        self.clear_value_facts();
        let pre_flow = self.flow_truthy.clone();
        self.current = body_blk;
        let saved_truthy = self.push_loop_cond_truthy(Some(&cond), true);
        self.parse_substatement()?;
        self.truthy_locals.truncate(saved_truthy);
        let body_restored = self.flow_restored_fallthrough;
        self.jump(head);
        let ctx = self.loops.pop().expect("loop ctx");
        self.finish_loop_flow(&pre_flow, &ctx.break_flows, &ctx.continue_flows);
        if !ctx.breaks.is_empty() {
            let target = *exit.get_or_insert_with(|| self.new_block());
            for &b in &ctx.breaks {
                self.blocks[b].terminator = TerminatorV2::Jump { target };
            }
        }
        self.merge_loop_exit(&ctx, false, !always_true, &loop_span);
        self.flow_restored_fallthrough = body_restored && (!always_true || ctx.has_break);
        if always_true && !ctx.has_break {
            self.current = None;
            return Ok(true);
        }
        self.current = exit;
        Ok(false)
    }

    /// Lowers `for (init; cond; post) body`. The dispatch consumed the `for`.
    pub(super) fn parse_for_statement(&mut self) -> C11Result<bool> {
        let loop_start = self.index - 1;
        let saved_facts = self.snapshot_value_facts();
        self.enter_manual_scope();
        match self.parse_for_statement_scoped() {
            Ok((terminates, loop_span, body_restored)) => {
                let loop_end = self.index;
                self.leave_manual_scope(true);
                self.restore_unmentioned_value_facts(&saved_facts, loop_start..loop_end);
                if terminates {
                    self.emit_unreachable_return_terminator(&loop_span)?;
                }
                self.flow_restored_fallthrough = body_restored && !terminates;
                Ok(terminates)
            }
            Err(err) => {
                self.leave_manual_scope(false);
                Err(err)
            }
        }
    }

    /// Parses and lowers the scoped body of a `for` statement; the caller
    /// pairs `enter_manual_scope` / `leave_manual_scope` on every exit path.
    fn parse_for_statement_scoped(&mut self) -> C11Result<(bool, Range<usize>, bool)> {
        let loop_span = self.tokens[self.index - 1].span.clone();
        let ctrl_start = self.index;
        self.expect_sym("(")?;
        if !self.peek_sym(";") {
            if self.is_type_start_at(self.peek()) {
                self.parse_local_decl()?;
            } else {
                let init_expr = self.parse_expr()?;
                let t = self.lower_discarded_expr(&init_expr)?;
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
        // An absent condition is an unconditional sequential-fall-through
        // blocker: `for (;;)` never exits linearly (W5-P2).
        let always_true = match cond.as_ref() {
            None => true,
            Some(c) => self.loop_condition_always_true(c),
        };
        let (body_blk, mut exit) = if let Some(ref c) = cond {
            self.lower_loop_control(|this| this.lower_condition(c))?;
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
        let ctrl_end = self.index;
        if let Some(ref pe) = post_expr {
            self.clear_post_null_markers(pe);
        }
        let post_blk = post_expr
            .as_ref()
            .and_then(|_| head.map(|_| self.new_block()));
        let cont = post_blk.or(head);
        self.loops.push(LoopCtx {
            is_switch: false,
            continue_block: cont,
            breaks: Vec::new(),
            break_inits: Vec::new(),
            continue_inits: Vec::new(),
            break_flows: Vec::new(),
            continue_flows: Vec::new(),
            has_break: false,
            carry: self.loop_carry(Some((ctrl_start, ctrl_end))),
            ..LoopCtx::default()
        });
        self.clear_value_facts();
        let pre_flow = self.flow_truthy.clone();
        self.current = body_blk;
        let saved_truthy = self.push_loop_cond_truthy(cond.as_ref(), true);
        let body_start = self.index;
        self.parse_substatement()?;
        let body_end = self.index;
        let body_restored = self.flow_restored_fallthrough;
        let body_fallthrough = self.current.is_some();
        self.jump(cont);
        let ctx = self.loops.pop().expect("loop ctx");
        // r15 card 2: post runs after body/`continue`, never on entry; merge
        // body fall-through + continue snapshots. When neither reaches the
        // post block, type-check it without CFG edges so its `goto` cannot
        // make an unreachable label block look reachable.
        if let Some(ref pe) = post_expr {
            let post_reachable =
                post_blk.is_some_and(|pb| self.blocks_reachable_from(head).contains(&pb));
            if post_reachable {
                self.merge_loop_exit(&ctx, true, body_fallthrough, &loop_span);
                self.current = post_blk;
                self.lower_loop_control(|this| {
                    let t = this.lower_discarded_expr(pe)?;
                    if t != C11Type::Void {
                        this.emit(InstructionV2::Drop);
                    }
                    Ok(())
                })?;
                self.jump(head);
            } else {
                // The post expression is unreachable from the loop head:
                // type-check it in a dead zone so it neither commits
                // initialization state nor reports runtime uninitialized
                // reads. A function-level goto into a label in the body can
                // still detour to the post expression at runtime; keep the
                // parent live-check behavior in that case. Restore the
                // inherited dead-state count on both success and error paths.
                self.current = None;
                let dead_post = !self.loop_body_has_external_label_entry(body_start..body_end);
                let saved_dead = self.const_dead;
                if dead_post {
                    self.const_dead += 1;
                }
                let post_res = self.lower_loop_control(|this| {
                    let t = this.lower_discarded_expr(pe)?;
                    if t != C11Type::Void {
                        this.emit(InstructionV2::Drop);
                    }
                    Ok(())
                });
                self.const_dead = saved_dead;
                post_res?;
            }
        }
        self.truthy_locals.truncate(saved_truthy);
        self.finish_loop_flow(&pre_flow, &ctx.break_flows, &ctx.continue_flows);
        let has_reachable_break = self.loop_has_reachable_break(head, &ctx.breaks);
        if !ctx.breaks.is_empty() {
            let target = *exit.get_or_insert_with(|| self.new_block());
            for &b in &ctx.breaks {
                self.blocks[b].terminator = TerminatorV2::Jump { target };
            }
        }
        self.merge_loop_exit(&ctx, false, !always_true, &loop_span);
        self.current = exit;
        let terminates = always_true
            && !has_reachable_break
            && (cond.is_none() || !self.loop_has_unresolved_goto_escape(head));
        Ok((terminates, loop_span, body_restored))
    }
}

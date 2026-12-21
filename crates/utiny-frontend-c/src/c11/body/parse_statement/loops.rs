use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// W5-P2: merge the init states of the paths that reach the loop exit
    /// (`break` snapshots plus linear fall-through unless the condition is
    /// always true). A variable stays initialized only if initialized on every
    /// merged path, else `MaybeInit` for `E-CHECK-UNINIT-READ` after the loop.
    pub(in crate::c11::body) fn merge_break_inits(
        &mut self,
        snaps: &[Vec<BTreeMap<String, (InitState, bool)>>],
        include_fall_through: bool,
        branch_span: &Range<usize>,
        label_merge: bool,
    ) {
        if snaps.is_empty() && include_fall_through {
            return;
        }
        for (idx, sc) in self.scopes.iter_mut().enumerate() {
            let mut paths: Vec<BTreeMap<String, (InitState, bool)>> = Vec::new();
            if include_fall_through {
                paths.push(
                    sc.iter()
                        .map(|(k, v)| (k.clone(), (v.init, v.definitely_null)))
                        .collect(),
                );
            }
            for snap in snaps {
                if let Some(sc_snap) = snap.get(idx) {
                    paths.push(sc_snap.clone());
                }
            }
            if paths.is_empty() {
                continue;
            }
            let names: Vec<String> = sc.keys().cloned().collect();
            for k in &names {
                let loc = sc.get_mut(k).expect("scope key");
                let mut states: Vec<(InitState, bool)> = Vec::with_capacity(paths.len());
                for p in &paths {
                    if let Some(&(si, dn)) = p.get(k) {
                        states.push((si, dn));
                    }
                }
                if states.is_empty() {
                    continue;
                }
                if label_merge
                    && self.addressed.contains(k)
                    && states.iter().any(|&(s, _)| s != InitState::Uninitialized)
                {
                    states.retain(|&(s, _)| s != InitState::Uninitialized);
                }
                let all_init = states.iter().all(|&(s, _)| s == InitState::Initialized);
                let all_uninit = states.iter().all(|&(s, _)| s == InitState::Uninitialized);
                loc.init = if all_init {
                    InitState::Initialized
                } else if all_uninit {
                    InitState::Uninitialized
                } else {
                    loc.uninit_branch_span = Some(branch_span.clone());
                    InitState::MaybeInit
                };
                loc.definitely_null = states.iter().all(|&(_, dnull)| dnull);
                loc.init_guard = if loc.init == InitState::MaybeInit && label_merge {
                    guard_name(&paths, &names, k).into_iter().collect()
                } else {
                    Vec::new()
                };
            }
        }
    }

    /// Lowers `do { ... } while (cond);`. The dispatch consumed the `do`.
    pub(super) fn parse_do_while_statement(&mut self) -> C11Result<bool> {
        let loop_span = self.tokens[self.index - 1].span.clone();
        let body_blk = self.new_reachable_block();
        let cond_blk = self.new_reachable_block();
        self.jump(body_blk);
        self.loops.push(LoopCtx {
            is_switch: false,
            continue_block: cond_blk,
            breaks: Vec::new(),
            break_inits: Vec::new(),
            continue_inits: Vec::new(),
            has_break: false,
            carry: self.loop_carry(),
        });
        self.current = body_blk;
        let body_term = self.parse_substatement()?;
        let body_restored = self.flow_restored_fallthrough;
        self.jump(cond_blk);
        self.current = cond_blk;
        self.expect_kw("while")?;
        self.expect_sym("(")?;
        let cond = self.parse_expr()?;
        self.expect_sym(")")?;
        self.expect_sym(";")?;
        let always_true = cond.const_int_value(self.env).is_some_and(|v| v != 0);
        self.lower_loop_control(|this| this.lower_condition(&cond))?;
        let (yes, mut exit) = self.branch();
        if let (Some(y), Some(b)) = (yes, body_blk) {
            self.blocks[y].terminator = TerminatorV2::Jump { target: b };
        }
        let ctx = self.loops.pop().expect("loop ctx");
        let had_break = ctx.has_break || !ctx.breaks.is_empty();
        self.flow_restored_fallthrough = body_restored && (!always_true || had_break);
        if !ctx.breaks.is_empty() {
            let target = *exit.get_or_insert_with(|| self.new_block());
            for b in ctx.breaks {
                self.blocks[b].terminator = TerminatorV2::Jump { target };
            }
        }
        self.merge_break_inits(&ctx.break_inits, !always_true, &loop_span, false);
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
        self.lower_loop_control(|this| this.lower_condition(&cond))?;
        let (body_blk, mut exit) = self.branch();
        self.loops.push(LoopCtx {
            is_switch: false,
            continue_block: head,
            breaks: Vec::new(),
            break_inits: Vec::new(),
            continue_inits: Vec::new(),
            has_break: false,
            carry: self.loop_carry(),
        });
        self.current = body_blk;
        self.parse_substatement()?;
        let body_restored = self.flow_restored_fallthrough;
        self.jump(head);
        let ctx = self.loops.pop().expect("loop ctx");
        if !ctx.breaks.is_empty() {
            let target = *exit.get_or_insert_with(|| self.new_block());
            for b in ctx.breaks {
                self.blocks[b].terminator = TerminatorV2::Jump { target };
            }
        }
        self.merge_break_inits(&ctx.break_inits, !always_true, &loop_span, false);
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
        let loop_span = self.tokens[self.index - 1].span.clone();
        self.scopes.push(BTreeMap::new());
        self.emit(InstructionV2::ScopeEnter);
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
            has_break: false,
            carry: self.loop_carry(),
        });
        self.current = body_blk;
        self.parse_substatement()?;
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
                self.merge_break_inits(&ctx.continue_inits, body_fallthrough, &loop_span, false);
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
                self.current = None;
                self.lower_loop_control(|this| {
                    let t = this.lower_discarded_expr(pe)?;
                    if t != C11Type::Void {
                        this.emit(InstructionV2::Drop);
                    }
                    Ok(())
                })?;
            }
        }
        let has_reachable_break = self.loop_has_reachable_break(head, &ctx.breaks);
        if !ctx.breaks.is_empty() {
            let target = *exit.get_or_insert_with(|| self.new_block());
            for b in ctx.breaks {
                self.blocks[b].terminator = TerminatorV2::Jump { target };
            }
        }
        self.merge_break_inits(&ctx.break_inits, !always_true, &loop_span, false);
        self.current = exit;
        self.emit(InstructionV2::ScopeExit);
        if let Some(popped) = self.scopes.pop() {
            self.check_unused_scope(&popped);
        }
        let terminates = always_true
            && !has_reachable_break
            && (cond.is_none() || !self.loop_has_unresolved_goto_escape(head));
        if terminates {
            self.emit_unreachable_return_terminator(&loop_span)?;
        }
        self.flow_restored_fallthrough = body_restored && !terminates;
        Ok(terminates)
    }
}

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// True when the next tokens are `ident :`, a label.
    pub(super) fn is_label_statement(&self) -> bool {
        matches!(
            (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
            (
                Some(Token { kind: TokenKind::Ident(_), .. }),
                Some(Token { kind: TokenKind::Symbol(s), .. })
            ) if s == ":"
        )
    }

    /// Lowers `goto label;`. The dispatch consumed the `goto`.
    pub(super) fn parse_goto_statement(&mut self) -> C11Result<bool> {
        let goto_span = self.tokens[self.index - 1].span.clone();
        let (label, _) = self.expect_ident()?;
        self.expect_sym(";")?;
        let snapshot =
            (self.current.is_some() && self.const_dead == 0).then(|| self.snapshot_goto_edge());
        self.flow_truthy.clear();
        if self.const_dead == 0 && (self.current.is_some() || !self.emit_ir) {
            self.reachable_labels.insert(label.clone());
        }
        let target = self.get_or_create_label(&label);
        if let (Some(block), Some(snap)) = (target, snapshot) {
            self.goto_edges.entry(block).or_default().push(snap);
        }
        if self.const_dead == 0 {
            self.jump(target);
        }
        self.current = None;
        self.last_terminator_span = Some(goto_span);
        Ok(true)
    }

    /// Lowers a labeled statement, including a label directly before `}`.
    pub(super) fn parse_labeled_statement(&mut self) -> C11Result<bool> {
        let label_index = self.index;
        let (label, label_span) = self.expect_ident()?;
        self.label_positions.push((label.clone(), label_index));
        self.index += 1; // consume `:`
        let label_path_facts = self.snapshot_path_facts();
        self.flow_truthy.clear();
        let target = self.get_or_create_label(&label);
        // r18-c42: a label targeted by a reachable `goto` inside a dead
        // statement (e.g. a chained label after an untargeted one) clears
        // dead suppression for the labeled statement only; the enclosing
        // block restores its baseline afterwards.
        let saved_dead = self.const_dead;
        let restore_dead = saved_dead > 0 && self.reachable_labels.contains(&label);
        if restore_dead {
            self.const_dead = 0;
        }
        let has_fallthrough = self.current.is_some() && self.const_dead == 0;
        if self.const_dead == 0 {
            self.jump(target);
        }
        if let Some(block) = target {
            if let Some(edges) = self.goto_edges.remove(&block) {
                let fallthrough_facts =
                    (has_fallthrough && !restore_dead).then_some(label_path_facts);
                self.merge_label_inits(edges, has_fallthrough, &label_span, fallthrough_facts);
            }
        }
        self.asm_goto_bind_label(&label, &label_span);
        self.current = target;
        // A plain label directly before a case/default label (kernel
        // arch/x86/kernel/cpu/bugs.c `ibpb_on_vmexit: case ...:`) belongs to
        // the same switch body block; let the switch loop attach it.
        let outcome = if self.peek_sym("}") || self.peek_kw("case") || self.peek_kw("default") {
            Ok(false)
        } else if self.is_type_start_at(self.peek()) {
            self.parse_local_decl()
                .and_then(|()| self.expect_sym(";").map(|_| false))
        } else {
            self.parse_statement()
        };
        self.const_dead = saved_dead;
        if let Ok(t) = &outcome {
            if *t {
                self.flow_restored_fallthrough = false;
            } else if restore_dead {
                self.flow_restored_fallthrough = true;
            }
        }
        outcome
    }

    /// Lowers `break;`. The dispatch consumed the `break`.
    ///
    /// W5-P: `break` terminates the current path, so it returns `true` like
    /// `goto`/`return`. Branch merges in `parse_if_statement` then fold only
    /// the fall-through branches and no longer carry the unassigned state of
    /// a break path into the statements after the `if`. The init state at the
    /// break point is snapshotted (real loops only) so the enclosing loop in
    /// `parse_statement/loops.rs` can merge break-path states into its exit
    /// state; reads after the loop keep reporting when a break path leaves
    /// the variable unassigned.
    pub(super) fn parse_break_statement(&mut self) -> C11Result<bool> {
        let span = self.tokens[self.index - 1].span.clone();
        self.expect_sym(";")?;
        // Snapshot before taking `current`; switches (`continue_block == None`)
        // keep their existing behavior and are out of W5-P scope.
        let current = self.current;
        let reachable = (current.is_some() || !self.emit_ir) && self.const_dead == 0;
        let scrub = self.active_loop_written_names();
        let snapshot = match self.loops.last() {
            Some(ctx) if ctx.continue_block.is_some() && reachable => {
                let mut snap = self.snapshot_inits();
                super::super::loop_edge_scrub_fn::scrub_init_snap(&mut snap, &scrub);
                Some(snap)
            }
            _ => None,
        };
        let zero_flags = if snapshot.is_some() {
            Some(self.zero_flag_names())
        } else {
            None
        };
        let flow = match self.loops.last() {
            Some(_) if reachable => {
                let mut flow = self.flow_truthy.clone();
                super::super::loop_edge_scrub_fn::scrub_flow_facts(&mut flow, &scrub);
                Some(flow)
            }
            _ => None,
        };
        let Some(ctx) = self.loops.last_mut() else {
            return Err(c11_error(
                self.file,
                span,
                "E-C11-LOOP-CONTROL",
                "type_check",
                "break requires an enclosing loop",
            ));
        };
        if reachable {
            ctx.has_break = true;
        }
        if let Some(block) = current {
            ctx.breaks.push(block);
        }
        self.current = None;
        if let Some(inits) = snapshot {
            ctx.break_inits.push(inits);
            if let Some(zero_flags) = zero_flags {
                ctx.break_zero_flags.push(zero_flags);
            }
        }
        if let Some(flow) = flow {
            ctx.break_flows.push(flow);
        }
        self.last_terminator_span = Some(span);
        Ok(true)
    }

    /// Lowers `continue;`. The dispatch consumed the `continue`.
    ///
    /// W5-P: like `break`, `continue` ends the current path and returns
    /// `true`, so branch merges do not fold its state into later statements.
    pub(super) fn parse_continue_statement(&mut self) -> C11Result<bool> {
        let span = self.tokens[self.index - 1].span.clone();
        self.expect_sym(";")?;
        // `continue` targets the innermost *loop*, not the innermost
        // breakable construct: `switch` also pushes a `LoopCtx` (for `break`
        // bookkeeping) flagged `is_switch`, so it must be skipped here
        // (W5-T, 2026-12-19). A real loop whose `continue_block` is `None`
        // is legal — unreachable code, or a body lowered without IR after an
        // earlier error in the TU (`new_reachable_block()` yields `None`):
        // `jump(None)` emits nothing, exactly as before W5-T (W5-T2).
        let Some(idx) = self.loops.iter().rposition(|ctx| !ctx.is_switch) else {
            return Err(c11_error(
                self.file,
                span,
                "E-C11-LOOP-CONTROL",
                "type_check",
                "continue requires an enclosing loop",
            ));
        };
        let target = self.loops[idx].continue_block;
        let reachable = self.current.is_some() && self.const_dead == 0;
        let scrub = self.active_loop_written_names();
        let snapshot = reachable.then(|| {
            let mut snap = self.snapshot_inits();
            super::super::loop_edge_scrub_fn::scrub_init_snap(&mut snap, &scrub);
            snap
        });
        let zero_flags = reachable.then(|| self.zero_flag_names());
        let flow = reachable.then(|| {
            let mut flow = self.flow_truthy.clone();
            super::super::loop_edge_scrub_fn::scrub_flow_facts(&mut flow, &scrub);
            flow
        });
        self.jump(target);
        if let Some(snap) = snapshot {
            self.loops[idx].continue_inits.push(snap);
            if let Some(zero_flags) = zero_flags {
                self.loops[idx].continue_zero_flags.push(zero_flags);
            }
        }
        if let Some(flow) = flow {
            self.loops[idx].continue_flows.push(flow);
        }
        self.last_terminator_span = Some(span);
        Ok(true)
    }

    fn zero_flag_names(&self) -> BTreeSet<String> {
        self.flag_implies
            .iter()
            .filter(|(name, state)| {
                matches!(state, FlagState::Zero) && self.stable_guard_local(name)
            })
            .map(|(name, _)| name.clone())
            .collect()
    }
}

use super::super::condition_mutation_fn::mutated_or_escaped_locals;
use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lowers an `if`/`else` chain. The dispatch consumed the `if`.
    pub(super) fn parse_if_statement(&mut self) -> C11Result<bool> {
        let if_span = self.tokens[self.index - 1].span.clone();
        let entry_dead = self.const_dead;
        let entry_inits = self.snapshot_inits();
        let entry_origins = self.snapshot_origin_state();
        let entry_guards = self.snapshot_guards();
        let entry_flags = self.snapshot_flags();
        let entry_flow = self.flow_truthy.clone();
        let entry_truthy = self.truthy_locals.clone();
        self.expect_sym("(")?;
        let cond = self.parse_expr()?;
        self.expect_sym(")")?;
        let const_cond = self.const_int_value_scoped(&cond);
        let guard_true = self.condition_tag(&cond, true);
        let guard_false = self.condition_tag(&cond, false);
        if self.in_recovery_mode() {
            if let Some(cv) = const_cond {
                let truth = if cv != 0 { "true" } else { "false" };
                let mut w = Diagnostic::warning_with_span(
                    "W-CONST-CONDITION",
                    "type_check",
                    format!("`if` condition is always {truth}"),
                    self.span(&cond.span()),
                    "simplify the branch or replace the constant condition with a runtime check",
                );
                w.anchor = Some(format!(
                    "fn:{}/const_cond:{}",
                    self.function,
                    cond.span().start
                ));
                self.push_warning(w);
            }
        }
        self.lower_condition(&cond)?;
        let (yes, no) = self.branch();
        let pre_inits = self.snapshot_inits();
        let pre_origins = self.snapshot_origin_state();
        let pre_guards = self.snapshot_guards();
        let pre_flags = self.snapshot_flags();
        let pre_writes = self.snapshot_writes();
        let pre_flow = self.flow_truthy.clone();
        let then_dead = const_cond == Some(0);
        if then_dead {
            self.const_dead += 1;
        }
        self.current = yes;
        let mut then_truthy = Vec::new();
        if entry_dead == 0 {
            self.refine_value_facts_for_condition(&cond, true);
            self.collect_truthy_when(&cond, true, &mut then_truthy);
        }
        let saved_truthy = self.truthy_locals.len();
        self.truthy_locals.extend(then_truthy.iter().cloned());
        let then_truthy_ctx = self.truthy_locals.clone();
        if entry_dead == 0 {
            if !then_dead && self.predicate_paths_enabled {
                for fact in &then_truthy {
                    self.push_flow_fact(fact);
                }
            }
            self.apply_flag_implications(&cond, true);
            self.apply_pointer_origin_proofs(&cond, true);
        }
        let then_facts = if entry_dead == 0 && !then_dead {
            self.origin_guard_facts_for(&cond, true)
        } else {
            Vec::new()
        };
        self.origin_fact_frames.push(then_facts);
        let then_res = self.parse_substatement();
        self.origin_fact_frames.pop();
        let then_restored = self.flow_restored_fallthrough;
        self.truthy_locals.truncate(saved_truthy);
        if then_dead {
            self.const_dead -= 1;
        }
        let then_term = then_res?;
        let then_exit = self.current;
        let then_inits = self.snapshot_inits();
        let then_origins = self.snapshot_origin_state();
        let then_guards = self.snapshot_guards();
        let then_flags = self.snapshot_flags();
        let then_writes = self.changed_writes(&pre_writes);
        let then_flow = self.flow_truthy.clone();
        self.restore_inits(&pre_inits);
        self.restore_origin_state(&pre_origins);
        self.restore_guards(&pre_guards);
        self.restore_flags(&pre_flags);
        self.flow_truthy = pre_flow.clone();
        let pre_else_writes = self.snapshot_writes();
        self.current = no;
        if entry_dead == 0 {
            self.refine_value_facts_for_condition(&cond, false);
        }
        let has_else = self.consume_kw("else");
        let else_dead = const_cond.is_some_and(|v| v != 0);
        let mut else_truthy = Vec::new();
        if entry_dead == 0 {
            self.collect_truthy_when(&cond, false, &mut else_truthy);
        }
        let saved_else_truthy = self.truthy_locals.len();
        self.truthy_locals.extend(else_truthy.iter().cloned());
        let else_truthy_ctx = self.truthy_locals.clone();
        if entry_dead == 0 {
            if has_else && !else_dead && self.predicate_paths_enabled {
                for fact in &else_truthy {
                    self.push_flow_fact(fact);
                }
            }
            self.apply_flag_implications(&cond, false);
            if has_else && !else_dead {
                self.apply_pointer_origin_proofs(&cond, false);
            }
        }
        let mut else_restored = false;
        let else_term = if has_else {
            if else_dead {
                self.const_dead += 1;
            }
            let else_facts = if entry_dead == 0 && !else_dead {
                self.origin_guard_facts_for(&cond, false)
            } else {
                Vec::new()
            };
            self.origin_fact_frames.push(else_facts);
            let else_res = self.parse_substatement();
            self.origin_fact_frames.pop();
            else_restored = self.flow_restored_fallthrough;
            if else_dead {
                self.const_dead -= 1;
            }
            else_res?
        } else {
            false
        };
        self.truthy_locals.truncate(saved_else_truthy);
        let else_flow = self.flow_truthy.clone();
        let else_inits = self.snapshot_inits();
        let else_origins = self.snapshot_origin_state();
        let else_guards = self.snapshot_guards();
        let else_flags = self.snapshot_flags();
        let else_writes = self.changed_writes(&pre_else_writes);
        let final_restored = (then_restored && !then_term) || (else_restored && !else_term);
        if entry_dead > 0 {
            // The whole `if` is unreachable (`const_dead > 0`): branches were
            // parsed only for diagnostics/type checking. Restore every live
            // analysis state, unless a reachable label inside one branch
            // genuinely restored sequential flow.
            if then_restored && !then_term {
                self.restore_inits(&then_inits);
                self.restore_origin_state(&then_origins);
                self.restore_guards(&then_guards);
                self.restore_flags(&then_flags);
                self.flow_truthy = then_flow;
            } else if else_restored && !else_term {
                self.restore_inits(&else_inits);
                self.restore_origin_state(&else_origins);
                self.restore_guards(&else_guards);
                self.restore_flags(&else_flags);
                self.flow_truthy = else_flow;
            } else {
                self.restore_inits(&entry_inits);
                self.restore_origin_state(&entry_origins);
                self.restore_guards(&entry_guards);
                self.restore_flags(&entry_flags);
                self.flow_truthy = entry_flow;
            }
            self.truthy_locals = entry_truthy;
        } else {
            let has_continuation = then_exit.is_some() || self.current.is_some() || final_restored;
            if let Some(cv) = const_cond {
                // Constant condition: only the reachable arm contributes
                // init/guard/flag state. The other arm was still parsed with
                // `const_dead` for syntax and type checking, but its
                // assignments and guards must not pollute the live flow.
                if cv == 0 {
                    self.restore_inits(&else_inits);
                    self.restore_origin_state(&else_origins);
                    self.restore_guards(&else_guards);
                    self.restore_flags(&else_flags);
                } else {
                    self.restore_inits(&then_inits);
                    self.restore_origin_state(&then_origins);
                    self.restore_guards(&then_guards);
                    self.restore_flags(&then_flags);
                }
            } else {
                self.merge_branch_inits(&BranchMerge {
                    then_snap: &then_inits,
                    else_snap: &else_inits,
                    then_guards: &then_guards,
                    else_guards: &else_guards,
                    then_truthy: &then_truthy_ctx,
                    else_truthy: &else_truthy_ctx,
                    then_flags: &then_flags,
                    else_flags: &else_flags,
                    then_writes: &then_writes,
                    else_writes: &else_writes,
                    then_term,
                    else_term,
                    branch_span: &if_span,
                    cond_guards: (guard_true.as_deref(), guard_false.as_deref()),
                });
                self.merge_branch_origin_state(
                    &then_origins,
                    &else_origins,
                    &then_inits,
                    &else_inits,
                    then_term,
                    else_term,
                );
                self.merge_branch_flags(&then_flags, &else_flags, then_term, else_term);
                if then_term && !has_else {
                    self.clear_null_facts_on_else_continuation(&cond, &else_truthy);
                }
            }
            self.merge_if_flow(&IfFlowInput {
                then_flow: &then_flow,
                else_flow: &else_flow,
                then_truthy: &then_truthy,
                else_truthy: &else_truthy,
                then_writes: &then_writes,
                else_writes: &else_writes,
                const_cond,
                has_else,
                then_term,
                else_term,
                has_continuation,
            });
        }
        self.current = match (then_exit, self.current) {
            (Some(y), Some(n)) => {
                let join = self.new_block();
                self.blocks[y].terminator = TerminatorV2::Jump { target: join };
                self.blocks[n].terminator = TerminatorV2::Jump { target: join };
                Some(join)
            }
            (y, n) => y.or(n),
        };
        let terminates = match const_cond {
            Some(v) if v != 0 => then_term,
            Some(_) => has_else && else_term,
            None => then_term && else_term,
        };
        if terminates && self.current.is_some() {
            self.emit_unreachable_return_terminator(&if_span)?;
        }
        self.flow_restored_fallthrough = final_restored;
        Ok(terminates)
    }

    /// When an `if` has no `else` and its `then` arm terminates, every path
    /// reaching the continuation satisfies the condition's false polarity.
    /// Plain locals proven truthy there are non-null, so a prior null
    /// assignment cannot be reported as dereferenced (mm/page_alloc.c).
    /// Locals written or address-escaped while the condition is evaluated
    /// are excluded: their false-polarity truthiness is stale, and a null
    /// assignment inside the condition must survive into the continuation.
    fn clear_null_facts_on_else_continuation(&mut self, cond: &Expr, else_truthy: &[String]) {
        let unstable = mutated_or_escaped_locals(cond, self.tokens);
        for name in else_truthy {
            if unstable.contains(name) {
                continue;
            }
            if let Some(loc) = self.find_local_mut(name) {
                loc.definitely_null = false;
            }
        }
    }
}

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lowers an `if`/`else` chain. The dispatch consumed the `if`.
    pub(super) fn parse_if_statement(&mut self) -> C11Result<bool> {
        let if_span = self.tokens[self.index - 1].span.clone();
        self.expect_sym("(")?;
        let cond = self.parse_expr()?;
        self.expect_sym(")")?;
        let const_cond = cond.const_int_value(self.env);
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
        let then_dead = const_cond == Some(0);
        if then_dead {
            self.const_dead += 1;
        }
        self.current = yes;
        let mut then_truthy = Vec::new();
        self.collect_truthy_when(&cond, true, &mut then_truthy);
        let saved_truthy = self.truthy_locals.len();
        self.truthy_locals.extend(then_truthy);
        self.apply_flag_implications(&cond, true);
        let then_res = self.parse_substatement();
        self.truthy_locals.truncate(saved_truthy);
        if then_dead {
            self.const_dead -= 1;
        }
        let then_term = then_res?;
        let then_exit = self.current;
        let then_inits = self.snapshot_inits();
        self.restore_inits(&pre_inits);
        self.current = no;
        let has_else = self.consume_kw("else");
        let else_dead = const_cond.is_some_and(|v| v != 0);
        self.apply_flag_implications(&cond, false);
        let else_term = if has_else {
            if else_dead {
                self.const_dead += 1;
            }
            let mut else_truthy = Vec::new();
            self.collect_truthy_when(&cond, false, &mut else_truthy);
            let saved_else_truthy = self.truthy_locals.len();
            self.truthy_locals.extend(else_truthy);
            let else_res = self.parse_substatement();
            self.truthy_locals.truncate(saved_else_truthy);
            if else_dead {
                self.const_dead -= 1;
            }
            else_res?
        } else {
            false
        };
        let else_inits = self.snapshot_inits();
        self.merge_branch_inits(
            &then_inits,
            &else_inits,
            then_term,
            else_term,
            &if_span,
            (guard_true.as_deref(), guard_false.as_deref()),
        );
        match const_cond {
            Some(0) => self.restore_inits(&else_inits),
            Some(_) if has_else => self.restore_inits(&then_inits),
            _ => {}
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
        Ok(terminates)
    }
}

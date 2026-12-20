use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lowers an `if`/`else` chain. The dispatch consumed the `if`.
    pub(super) fn parse_if_statement(&mut self) -> C11Result<bool> {
        let if_span = self.tokens[self.index - 1].span.clone();
        self.expect_sym("(")?;
        let cond = self.parse_expr()?;
        self.expect_sym(")")?;
        let const_cond = cond.const_int_value(self.env);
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
        self.current = yes;
        let then_term = self.parse_substatement()?;
        let then_exit = self.current;
        let then_inits = self.snapshot_inits();
        self.restore_inits(&pre_inits);
        self.current = no;
        let has_else = self.consume_kw("else");
        let else_term = if has_else {
            self.parse_substatement()?
        } else {
            false
        };
        let else_inits = self.snapshot_inits();
        self.merge_branch_inits(&then_inits, &else_inits, then_term, else_term, &if_span);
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

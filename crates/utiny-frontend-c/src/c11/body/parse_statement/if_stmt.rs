use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lowers an `if`/`else` chain. The dispatch consumed the `if`.
    pub(super) fn parse_if_statement(&mut self) -> C11Result<bool> {
        let if_span = self.tokens[self.index - 1].span.clone();
        self.expect_sym("(")?;
        let cond = self.parse_expr()?;
        self.expect_sym(")")?;
        if self.in_recovery_mode() {
            if let Some(cv) = cond.const_int_value(self.env) {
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
        let then_term = self.parse_statement()?;
        let then_exit = self.current;
        let then_inits = self.snapshot_inits();
        self.restore_inits(&pre_inits);
        self.current = no;
        let else_term = if self.consume_kw("else") {
            self.parse_statement()?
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
        Ok(then_term && else_term)
    }
}

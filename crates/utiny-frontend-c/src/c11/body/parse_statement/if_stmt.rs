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
        // GNU `if (__builtin_constant_p(x))` idiom (kernel:
        // arch/x86/include/asm/bitops.h:287): a constant condition picks its
        // branch at parse time — the same contract as the body-channel
        // `__builtin_choose_expr`, whose unselected branch parses for
        // validity but is never lowered (clang parity). A folded condition
        // cannot carry side effects: `const_int_value` only leaves constant
        // leaves, so skipping its emission drops no observable evaluation.
        match cond.const_int_value(self.env) {
            None => self.parse_if_two_arm(cond, if_span),
            Some(0) => self.parse_if_constant_false(),
            Some(_) => self.parse_if_constant_true(),
        }
    }

    /// The original two-arm lowering: both branches lower and merge.
    fn parse_if_two_arm(&mut self, cond: Expr, if_span: Range<usize>) -> C11Result<bool> {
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

    /// Parses one arm into an isolated no-emit block: the tokens parse for
    /// validity (syntax and type diagnostics stay), but nothing reaches the
    /// IR. Initializers recorded inside the dead arm are discarded by the
    /// caller via `restore_inits`.
    fn parse_dead_arm(&mut self) -> C11Result<bool> {
        let saved_emit = self.emit_ir;
        let dead = self.new_block();
        self.current = Some(dead);
        self.emit_ir = false;
        self.dead_arm_depth += 1;
        let parsed = self.parse_statement();
        // Restored even on the error path so the live flow keeps emitting.
        self.dead_arm_depth -= 1;
        self.emit_ir = saved_emit;
        // The arm never executes, but its blocks still go through the IR
        // shape check: no-emit mode skipped the value instructions while
        // statement terminators (a return with an operand count) still
        // expect them, so every dead block ends in a stack-neutral
        // self-jump instead of inheriting the skipped shape.
        for b in dead..self.blocks.len() {
            self.blocks[b].terminator = TerminatorV2::Jump { target: b };
        }
        self.current = None;
        parsed
    }

    /// Constant-false `if` (the kernel `__builtin_constant_p(word)` shape):
    /// the then-arm is dead; the else-arm, if any, is the only live
    /// continuation and lowers on the pre-if block. No test is emitted: the
    /// folded condition has no side effects.
    fn parse_if_constant_false(&mut self) -> C11Result<bool> {
        let pre_inits = self.snapshot_inits();
        let live = self.current;
        self.parse_dead_arm()?;
        self.restore_inits(&pre_inits);
        self.current = live;
        if self.consume_kw("else") {
            return self.parse_statement();
        }
        Ok(false)
    }

    /// Constant-true `if`: the then-arm is the only live continuation (no
    /// test is emitted); the else-arm, if any, is dead.
    fn parse_if_constant_true(&mut self) -> C11Result<bool> {
        let then_term = self.parse_statement()?;
        let then_exit = self.current;
        let then_inits = self.snapshot_inits();
        if self.consume_kw("else") {
            self.parse_dead_arm()?;
            self.restore_inits(&then_inits);
        }
        self.current = then_exit;
        Ok(then_term)
    }
}

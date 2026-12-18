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
        let target = self.get_or_create_label(&label);
        self.jump(target);
        self.current = None;
        self.last_terminator_span = Some(goto_span);
        Ok(true)
    }

    /// Lowers a labeled statement, including a label directly before `}`.
    pub(super) fn parse_labeled_statement(&mut self) -> C11Result<bool> {
        let (label, _) = self.expect_ident()?;
        self.index += 1; // consume `:`
        let target = self.get_or_create_label(&label);
        self.jump(target);
        self.current = target;
        if self.peek_sym("}") {
            return Ok(false);
        }
        if is_type_specifier_start(self.peek(), self.env) {
            self.parse_local_decl()?;
            self.expect_sym(";")?;
            return Ok(false);
        }
        self.parse_statement()
    }

    /// Lowers `break;`. The dispatch consumed the `break`.
    pub(super) fn parse_break_statement(&mut self) -> C11Result<bool> {
        let span = self.tokens[self.index - 1].span.clone();
        self.expect_sym(";")?;
        let Some(ctx) = self.loops.last_mut() else {
            return Err(c11_error(
                self.file,
                span,
                "E-C11-LOOP-CONTROL",
                "type_check",
                "break requires an enclosing loop",
            ));
        };
        ctx.has_break = true;
        ctx.breaks.extend(self.current.take());
        self.last_terminator_span = Some(span);
        Ok(false)
    }

    /// Lowers `continue;`. The dispatch consumed the `continue`.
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
        let Some(ctx) = self.loops.iter().rev().find(|ctx| !ctx.is_switch) else {
            return Err(c11_error(
                self.file,
                span,
                "E-C11-LOOP-CONTROL",
                "type_check",
                "continue requires an enclosing loop",
            ));
        };
        self.jump(ctx.continue_block);
        self.last_terminator_span = Some(span);
        Ok(false)
    }
}

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lowers an expression statement: `(void)x;` unused suppression,
    /// `[[nodiscard]]` warning, then the value discard.
    pub(super) fn parse_expression_statement(&mut self) -> C11Result<bool> {
        let expr = self.parse_expr()?;
        self.expect_sym(";")?;
        let never_returns = self.expr_never_returns(&expr);
        // Standard C idiom `(void)x;` suppresses unused local/param warnings without emitting IR
        if let Expr::Cast(C11Type::Void, inner, _) = &expr {
            if let Expr::Var(vname, _) = inner.as_ref() {
                if let Some(loc) = self.find_local_mut(vname) {
                    loc.suppressed_unused = true;
                    loc.read_count += 1;
                    return Ok(false);
                }
            }
        }
        // ISO C23 §6.7.12.7: warn if return value of a `[[nodiscard]]` function is discarded
        if let Expr::Call(callee, _, cspan) = &expr {
            if let Expr::Var(fname, _) = callee.as_ref() {
                if self.in_recovery_mode()
                    && self.env.fn_attrs.get(fname).is_some_and(|a| a.nodiscard)
                {
                    let mut w = Diagnostic::warning_with_span(
                        "W-C23-NODISCARD",
                        "type_check",
                        format!("ignoring return value of `[[nodiscard]]` function `{fname}`"),
                        self.span(cspan),
                        format!("assign the return value or explicitly cast `(void){fname}(...)`"),
                    );
                    w.anchor = Some(format!(
                        "fn:{}/nodiscard:{fname}:{}",
                        self.function, cspan.start
                    ));
                    self.push_warning(w);
                }
            }
        }
        let had_current = self.current.is_some();
        match self.lower_discarded_expr(&expr) {
            Ok(ty) => {
                if never_returns || (had_current && self.current.is_none()) {
                    if ty != C11Type::Void {
                        self.emit(InstructionV2::Drop);
                    }
                    self.emit_unreachable_return_terminator(&expr.span())?;
                    return Ok(true);
                }
                // Inside a GNU statement expression the final expression
                // statement's value is the whole expression's value: keep it
                // on the IR stack instead of dropping it.
                if self.stmt_expr_depth == 1
                    && matches!(
                        self.tokens.get(self.index),
                        Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "}"
                    )
                {
                    self.stmt_expr_result_ty = Some(ty);
                } else if ty != C11Type::Void {
                    self.emit(InstructionV2::Drop);
                }
            }
            Err(err) if self.in_recovery_mode() => {
                self.push_diag(err);
            }
            Err(err) => return Err(err),
        }
        Ok(false)
    }
}

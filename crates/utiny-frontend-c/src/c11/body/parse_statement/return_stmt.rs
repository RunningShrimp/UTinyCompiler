use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lowers `return;` and `return expr;`, including the C11/C23 type checks.
    /// The dispatch consumed the `return`.
    pub(super) fn parse_return_statement(&mut self) -> C11Result<bool> {
        let span = self.tokens[self.index - 1].span.clone();
        if self.consume_sym(";") {
            if self.return_type != C11Type::Void {
                return Err(c11_error(
                    self.file,
                    span,
                    "E-TYPE-RETURN",
                    "type_check",
                    "non-void function must return a value",
                ));
            }
            self.end(TerminatorV2::Return { count: 0 });
            self.last_terminator_span = Some(span);
            return Ok(true);
        }
        let expr = self.parse_expr()?;
        self.expect_sym(";")?;
        self.last_terminator_span = Some(span);
        // GNU extension (clang and gcc compile it, `-pedantic` warns): `return
        // <void expression>;` in a `void` function evaluates the expression for
        // its side effects (W9L-B2: `return f(args);`). C11 6.8.6.4p1 does not
        // allow it, so the strict profile keeps the error below.
        if self.return_type == C11Type::Void
            && self.is_gnu_dialect()
            && self.expr_static_ty(&expr) == Some(C11Type::Void)
        {
            self.lower_expr(&expr)?;
            self.end(TerminatorV2::Return { count: 0 });
            return Ok(true);
        }
        if self.return_type == C11Type::Void {
            let mut err = c11_error(
                self.file,
                expr.span(),
                "E-TYPE-RETURN",
                "type_check",
                "void function cannot return a value",
            );
            err.anchor = Some(format!("fn:{}/return", self.function));
            if self.in_recovery_mode() {
                self.push_diag(err);
                return Ok(true);
            }
            return Err(err);
        }
        self.check_escaping_local_return(&expr)?;
        let ret_ty = self.return_type.clone();
        if let Err(mut err) = self.lower_expr_converted(&expr, &ret_ty) {
            if err.anchor.is_none() {
                err.anchor = Some(format!("fn:{}/return", self.function));
            }
            if self.in_recovery_mode() {
                self.push_diag(err);
                return Ok(true);
            }
            return Err(err);
        }
        self.end(TerminatorV2::Return { count: 1 });
        Ok(true)
    }
}

use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Handles a short variable declaration after `:=` was consumed.
    pub(super) fn parse_short_var_decl_stmt(&mut self, first: &Token<'a>) -> Go1Result<()> {
        let expr_start = self.cursor.tokens.as_slice();
        let expr = match self.parse_expr(1) {
            Ok(e) => e,
            Err(mut err) if self.in_recovery_mode() => {
                if err.anchor.is_none() {
                    err.anchor = Some(format!("fn:{}/var:{}", self.function, first.text));
                }
                let fp = self.push_diag(err);
                self.poison_local_symbol(first.text, &fp);
                self.skip_failed_expr_tail(expr_start);
                return self.bind_poisoned_local(first, Some(fp));
            }
            Err(err) => return Err(err),
        };
        if expr.is_poisoned() {
            let (root_fp, _) = expr.poison_info();
            if let Some(ref fp) = root_fp {
                self.poison_local_symbol(first.text, fp);
            }
            return self.bind_poisoned_local(first, root_fp);
        }
        let ty = self.resolve_expr_type(&expr, None)?;
        self.declare_local(first, ty, Some(&expr))
    }
}

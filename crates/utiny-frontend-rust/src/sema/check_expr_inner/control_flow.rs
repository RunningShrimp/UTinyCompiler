use super::*;

impl<'a> FnChecker<'a> {
    pub(super) fn check_if(
        &mut self,
        expr: &Expr,
        cond: &Expr,
        then_block: &Block,
        else_branch: &Option<Box<Expr>>,
        expected: Option<&Ty>,
    ) -> Ty {
        let ct = self.check_expr(cond, None);
        self.unify_or_report(&Ty::Bool, &ct, &cond.span);
        let saved = self.diverges;
        self.diverges = false;
        let tt = self.check_block(then_block, expected);
        let then_div = self.diverges;
        self.diverges = false;
        let et = match else_branch {
            Some(e) => {
                let t = self.check_expr(e, expected);
                Some((t, self.diverges))
            }
            None => None,
        };
        let else_div = et.as_ref().map(|(_, d)| *d).unwrap_or(false);
        self.diverges = saved || (then_div && else_branch.is_some() && else_div);
        match (tt, et) {
            (Some(a), Some((b, _))) => {
                if b == Ty::Never {
                    a
                } else if a == Ty::Never {
                    b
                } else {
                    self.unify_or_report(&a, &b, &expr.span)
                }
            }
            (Some(a), None) => {
                if a != Ty::Unit && a != Ty::Never {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!(
                            "`if` without `else` must have unit type, found `{}`",
                            a.display_in(self.prog)
                        ),
                        &expr.span,
                        "add an `else` branch or make the `if` body return unit",
                    ));
                }
                Ty::Unit
            }
            _ => Ty::Unit,
        }
    }

    pub(super) fn check_if_let(
        &mut self,
        expr: &Expr,
        pat: &Pattern,
        scrutinee: &Expr,
        then_block: &Block,
        else_branch: &Option<Box<Expr>>,
        expected: Option<&Ty>,
    ) -> Ty {
        let st = self.check_expr(scrutinee, None);
        self.check_pattern_with_scrut_mode(pat, &st);
        let saved = self.diverges;
        self.diverges = false;
        let tt = self.check_block(then_block, expected);
        let then_div = self.diverges;
        self.diverges = false;
        let et = else_branch.as_ref().map(|e| {
            let t = self.check_expr(e, expected);
            (t, self.diverges)
        });
        let else_div = et.as_ref().map(|(_, d)| *d).unwrap_or(false);
        self.diverges = saved || (then_div && else_branch.is_some() && else_div);
        match (tt, et) {
            (Some(a), Some((b, _))) => self.unify_or_report(&a, &b, &expr.span),
            _ => Ty::Unit,
        }
    }

    pub(super) fn check_loop(&mut self, body: &Block) -> Ty {
        self.loop_depth += 1;
        self.check_block(body, None);
        self.loop_depth -= 1;
        Ty::Never
    }

    pub(super) fn check_while(&mut self, cond: &Expr, body: &Block) -> Ty {
        let ct = self.check_expr(cond, None);
        self.unify_or_report(&Ty::Bool, &ct, &cond.span);
        self.loop_depth += 1;
        self.check_block(body, None);
        self.loop_depth -= 1;
        Ty::Unit
    }

    pub(super) fn check_while_let(&mut self, pat: &Pattern, scrutinee: &Expr, body: &Block) -> Ty {
        let st = self.check_expr(scrutinee, None);
        self.check_pattern_with_scrut_mode(pat, &st);
        self.loop_depth += 1;
        self.check_block(body, None);
        self.loop_depth -= 1;
        Ty::Unit
    }

    pub(super) fn check_for(&mut self, pat: &Pattern, iter: &Expr, body: &Block) -> Ty {
        let it = self.check_expr(iter, None);
        let item_ty = self.iterator_item_ty(&it, &iter.span);
        self.check_pattern_mode(pat, &item_ty, BindMode::Value);
        self.loop_depth += 1;
        self.check_block(body, None);
        self.loop_depth -= 1;
        Ty::Unit
    }

    pub(super) fn check_break(&mut self, expr: &Expr, value: &Option<Box<Expr>>) -> Ty {
        if self.loop_depth == 0 {
            self.error(err_span(
                "E-RUST-TYPE",
                "type_check",
                "`break` outside of a loop",
                &expr.span,
                "use `break` only inside loops",
            ));
        }
        if let Some(v) = value {
            self.check_expr(v, None);
        }
        self.diverges = true;
        Ty::Never
    }

    pub(super) fn check_continue(&mut self, expr: &Expr) -> Ty {
        if self.loop_depth == 0 {
            self.error(err_span(
                "E-RUST-TYPE",
                "type_check",
                "`continue` outside of a loop",
                &expr.span,
                "use `continue` only inside loops",
            ));
        }
        self.diverges = true;
        Ty::Never
    }
}

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// `Expr::const_int_value` over a copy in which every `sizeof(expr)`
    /// operand is replaced by its size literal (video-vga.c:
    /// `sizeof(gmode)/sizeof(*(gmode))`): the plain evaluator folds
    /// `sizeof(T)` but cannot type an expression operand.
    pub(super) fn const_int_value_with_sizeof(&mut self, expr: &Expr) -> Option<i128> {
        self.with_sizeof_literals(expr)?.const_int_value(self.env)
    }

    /// Copy of `expr` with each `sizeof(expr)` node turned into its integer
    /// literal (type `size_t`); `None` when an operand has no static size.
    fn with_sizeof_literals(&mut self, expr: &Expr) -> Option<Expr> {
        match expr {
            Expr::SizeofValue(inner, span) => Some(Expr::IntLit(
                C11Type::ULong,
                self.eval_sizeof_expr(inner, span).ok()?,
                span.clone(),
            )),
            Expr::Unary(op, inner, span) => Some(Expr::Unary(
                *op,
                Box::new(self.with_sizeof_literals(inner)?),
                span.clone(),
            )),
            Expr::Binary(op, l, r, span) => Some(Expr::Binary(
                *op,
                Box::new(self.with_sizeof_literals(l)?),
                Box::new(self.with_sizeof_literals(r)?),
                span.clone(),
            )),
            Expr::Ternary(cond, yes, no, span) => Some(Expr::Ternary(
                Box::new(self.with_sizeof_literals(cond)?),
                Box::new(self.with_sizeof_literals(yes)?),
                Box::new(self.with_sizeof_literals(no)?),
                span.clone(),
            )),
            other => Some(other.clone()),
        }
    }
}

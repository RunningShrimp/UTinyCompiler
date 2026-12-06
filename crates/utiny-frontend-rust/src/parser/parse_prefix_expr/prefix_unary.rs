use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_prefix_unary(
        &mut self,
        start: usize,
        origin: Option<Arc<MacroOrigin>>,
        allow_struct: bool,
    ) -> Option<Expr> {
        if self.eat(&TokenKind::Minus) {
            let expr = self.parse_expr_bp(26, allow_struct);
            let end = self.prev_end(start);
            return Some(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(expr),
                },
                span: self.span_from(start, end),
                origin,
            });
        }
        if self.eat(&TokenKind::Bang) {
            let expr = self.parse_expr_bp(26, allow_struct);
            let end = self.prev_end(start);
            return Some(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::Not,
                    expr: Box::new(expr),
                },
                span: self.span_from(start, end),
                origin,
            });
        }
        if self.eat(&TokenKind::Star) {
            let expr = self.parse_expr_bp(26, allow_struct);
            let end = self.prev_end(start);
            return Some(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::Deref,
                    expr: Box::new(expr),
                },
                span: self.span_from(start, end),
                origin,
            });
        }
        if self.eat(&TokenKind::Amp) {
            let mutable = self.eat_kw("mut");
            let expr = self.parse_expr_bp(26, allow_struct);
            let end = self.prev_end(start);
            return Some(Expr {
                kind: ExprKind::Ref {
                    mutable,
                    expr: Box::new(expr),
                },
                span: self.span_from(start, end),
                origin,
            });
        }
        // `&&x` parsed as `&(&x)`!
        if self.eat(&TokenKind::AndAnd) {
            let mutable = self.eat_kw("mut");
            let inner = self.parse_expr_bp(26, allow_struct);
            let end = self.prev_end(start);
            let inner_ref = Expr {
                kind: ExprKind::Ref {
                    mutable,
                    expr: Box::new(inner),
                },
                span: self.span_from(start, end),
                origin: origin.clone(),
            };
            return Some(Expr {
                kind: ExprKind::Ref {
                    mutable: false,
                    expr: Box::new(inner_ref),
                },
                span: self.span_from(start, end),
                origin,
            });
        }
        None
    }
}

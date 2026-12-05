use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_or(&mut self, allow_struct_lit: bool) -> Expr {
        let mut lhs = self.parse_and(allow_struct_lit);
        while self.eat(&TokenKind::OrOr).is_some() {
            let rhs = self.parse_and(allow_struct_lit);
            let span = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinaryOp::Or,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }
        lhs
    }

    fn parse_and(&mut self, allow_struct_lit: bool) -> Expr {
        let mut lhs = self.parse_eq(allow_struct_lit);
        while self.eat(&TokenKind::AndAnd).is_some() {
            let rhs = self.parse_eq(allow_struct_lit);
            let span = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinaryOp::And,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }
        lhs
    }

    fn parse_eq(&mut self, allow_struct_lit: bool) -> Expr {
        let mut lhs = self.parse_cmp(allow_struct_lit);
        loop {
            let op = match self.peek().kind {
                TokenKind::EqEq => BinaryOp::Eq,
                TokenKind::NotEq => BinaryOp::Ne,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_cmp(allow_struct_lit);
            let span = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }
        lhs
    }

    fn parse_cmp(&mut self, allow_struct_lit: bool) -> Expr {
        let mut lhs = self.parse_add(allow_struct_lit);
        loop {
            let op = match self.peek().kind {
                TokenKind::Lt => BinaryOp::Lt,
                TokenKind::LtEq => BinaryOp::Le,
                TokenKind::Gt => BinaryOp::Gt,
                TokenKind::GtEq => BinaryOp::Ge,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_add(allow_struct_lit);
            let span = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }
        lhs
    }

    fn parse_add(&mut self, allow_struct_lit: bool) -> Expr {
        let mut lhs = self.parse_mul(allow_struct_lit);
        loop {
            let op = match self.peek().kind {
                TokenKind::Plus => BinaryOp::Add,
                TokenKind::Minus => BinaryOp::Sub,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_mul(allow_struct_lit);
            let span = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }
        lhs
    }

    fn parse_mul(&mut self, allow_struct_lit: bool) -> Expr {
        let mut lhs = self.parse_unary(allow_struct_lit);
        loop {
            let op = match self.peek().kind {
                TokenKind::Star => BinaryOp::Mul,
                TokenKind::Slash => BinaryOp::Div,
                TokenKind::Percent => BinaryOp::Rem,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_unary(allow_struct_lit);
            let span = lhs.span.start..rhs.span.end;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }
        lhs
    }

    fn parse_unary(&mut self, allow_struct_lit: bool) -> Expr {
        match self.peek().kind {
            TokenKind::Minus => {
                let start = self.bump().span.start;
                let inner = self.parse_unary(allow_struct_lit);
                let span = start..inner.span.end;
                Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Neg,
                        expr: Box::new(inner),
                    },
                    span,
                }
            }
            TokenKind::Bang => {
                let start = self.bump().span.start;
                let inner = self.parse_unary(allow_struct_lit);
                let span = start..inner.span.end;
                Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(inner),
                    },
                    span,
                }
            }
            _ => self.parse_postfix(allow_struct_lit),
        }
    }

    fn parse_postfix(&mut self, allow_struct_lit: bool) -> Expr {
        let mut expr = self.parse_primary(allow_struct_lit);
        while self.eat(&TokenKind::Dot).is_some() {
            match self.peek().kind.clone() {
                TokenKind::Ident(field) => {
                    let tok = self.bump();
                    let span = expr.span.start..tok.span.end;
                    expr = Expr {
                        kind: ExprKind::FieldAccess {
                            base: Box::new(expr),
                            field,
                            field_span: tok.span,
                        },
                        span,
                    };
                }
                _ => {
                    let sp = self.peek().span.clone();
                    self.emit_syntax(
                        sp,
                        "expected field name after `.`",
                        "provide a struct field identifier after `.`",
                        format!("fn:{}:field_access", self.current_fn),
                        None,
                    );
                    break;
                }
            }
        }
        expr
    }
}

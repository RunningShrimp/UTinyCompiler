use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_conditional(&mut self) -> Expr {
        if matches!(self.peek(), TokenKind::Lambda) {
            return self.parse_lambda();
        }
        let body = self.parse_or();
        if self.eat(&TokenKind::If) {
            let test = self.parse_or();
            self.expect(&TokenKind::Else, "`else`");
            let orelse = self.parse_conditional();
            let span = body.span.start..orelse.span.end;
            return Expr {
                kind: ExprKind::IfExp {
                    test: Box::new(test),
                    body: Box::new(body),
                    orelse: Box::new(orelse),
                },
                span,
            };
        }
        body
    }

    fn parse_lambda(&mut self) -> Expr {
        let start = self.cur_span().start;
        self.advance(); // `lambda`
        let args = if matches!(self.peek(), TokenKind::Colon) {
            Arguments::default()
        } else {
            self.parse_parameters(TokenKind::Colon)
        };
        self.expect_colon("`lambda` parameters");
        let body = self.parse_conditional();
        let end = body.span.end;
        Expr {
            kind: ExprKind::Lambda {
                args: Box::new(args),
                body: Box::new(body),
            },
            span: start..end,
        }
    }

    pub(super) fn parse_or(&mut self) -> Expr {
        let first = self.parse_and();
        if !matches!(self.peek(), TokenKind::Or) {
            return first;
        }
        let start = first.span.start;
        let mut values = vec![first];
        while self.eat(&TokenKind::Or) {
            values.push(self.parse_and());
        }
        let end = values.last().map_or(start, |v| v.span.end);
        Expr {
            kind: ExprKind::BoolOp {
                op: BoolOp::Or,
                values,
            },
            span: start..end,
        }
    }

    fn parse_and(&mut self) -> Expr {
        let first = self.parse_not();
        if !matches!(self.peek(), TokenKind::And) {
            return first;
        }
        let start = first.span.start;
        let mut values = vec![first];
        while self.eat(&TokenKind::And) {
            values.push(self.parse_not());
        }
        let end = values.last().map_or(start, |v| v.span.end);
        Expr {
            kind: ExprKind::BoolOp {
                op: BoolOp::And,
                values,
            },
            span: start..end,
        }
    }

    fn parse_not(&mut self) -> Expr {
        if self.eat(&TokenKind::Not) {
            let start = self.prev_span().start;
            let operand = self.parse_not();
            let end = operand.span.end;
            return Expr {
                kind: ExprKind::UnaryOp {
                    op: UnaryOp::Not,
                    operand: Box::new(operand),
                },
                span: start..end,
            };
        }
        self.parse_compare()
    }

    fn parse_compare(&mut self) -> Expr {
        let left = self.parse_bitor();
        let mut ops = Vec::new();
        let mut comparators = Vec::new();
        while let Some(op) = self.eat_cmp_op() {
            ops.push(op);
            comparators.push(self.parse_bitor());
        }
        if ops.is_empty() {
            return left;
        }
        let start = left.span.start;
        let end = comparators.last().map_or(left.span.end, |c| c.span.end);
        Expr {
            kind: ExprKind::Compare {
                left: Box::new(left),
                ops,
                comparators,
            },
            span: start..end,
        }
    }

    fn eat_cmp_op(&mut self) -> Option<CmpOp> {
        match self.peek() {
            TokenKind::EqEq => {
                self.advance();
                Some(CmpOp::Eq)
            }
            TokenKind::NotEq => {
                self.advance();
                Some(CmpOp::NotEq)
            }
            TokenKind::Lt => {
                self.advance();
                Some(CmpOp::Lt)
            }
            TokenKind::LtEq => {
                self.advance();
                Some(CmpOp::LtE)
            }
            TokenKind::Gt => {
                self.advance();
                Some(CmpOp::Gt)
            }
            TokenKind::GtEq => {
                self.advance();
                Some(CmpOp::GtE)
            }
            TokenKind::In => {
                self.advance();
                Some(CmpOp::In)
            }
            TokenKind::Is => {
                self.advance();
                if self.eat(&TokenKind::Not) {
                    Some(CmpOp::IsNot)
                } else {
                    Some(CmpOp::Is)
                }
            }
            TokenKind::Not if matches!(self.peek_at(1), TokenKind::In) => {
                self.advance();
                self.advance();
                Some(CmpOp::NotIn)
            }
            _ => None,
        }
    }

    pub(super) fn parse_bitor(&mut self) -> Expr {
        let mut left = self.parse_bitxor();
        while self.eat(&TokenKind::Pipe) {
            let right = self.parse_bitxor();
            let span = left.span.start..right.span.end;
            left = Expr {
                kind: ExprKind::BinOp {
                    left: Box::new(left),
                    op: BinOp::BitOr,
                    right: Box::new(right),
                },
                span,
            };
        }
        left
    }

    fn parse_bitxor(&mut self) -> Expr {
        let mut left = self.parse_bitand();
        while self.eat(&TokenKind::Caret) {
            let right = self.parse_bitand();
            let span = left.span.start..right.span.end;
            left = Expr {
                kind: ExprKind::BinOp {
                    left: Box::new(left),
                    op: BinOp::BitXor,
                    right: Box::new(right),
                },
                span,
            };
        }
        left
    }

    fn parse_bitand(&mut self) -> Expr {
        let mut left = self.parse_shift();
        while self.eat(&TokenKind::Amp) {
            let right = self.parse_shift();
            let span = left.span.start..right.span.end;
            left = Expr {
                kind: ExprKind::BinOp {
                    left: Box::new(left),
                    op: BinOp::BitAnd,
                    right: Box::new(right),
                },
                span,
            };
        }
        left
    }

    fn parse_shift(&mut self) -> Expr {
        let mut left = self.parse_add();
        loop {
            let op = match self.peek() {
                TokenKind::LShift => BinOp::LShift,
                TokenKind::RShift => BinOp::RShift,
                _ => break,
            };
            self.advance();
            let right = self.parse_add();
            let span = left.span.start..right.span.end;
            left = Expr {
                kind: ExprKind::BinOp {
                    left: Box::new(left),
                    op,
                    right: Box::new(right),
                },
                span,
            };
        }
        left
    }

    fn parse_add(&mut self) -> Expr {
        let mut left = self.parse_mul();
        loop {
            let op = match self.peek() {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => break,
            };
            self.advance();
            let right = self.parse_mul();
            let span = left.span.start..right.span.end;
            left = Expr {
                kind: ExprKind::BinOp {
                    left: Box::new(left),
                    op,
                    right: Box::new(right),
                },
                span,
            };
        }
        left
    }
}

use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_mul(&mut self) -> Expr {
        let mut left = self.parse_unary();
        loop {
            let op = match self.peek() {
                TokenKind::Star => BinOp::Mult,
                TokenKind::At => BinOp::MatMult,
                TokenKind::Slash => BinOp::Div,
                TokenKind::DoubleSlash => BinOp::FloorDiv,
                TokenKind::Percent => BinOp::Mod,
                _ => break,
            };
            self.advance();
            let right = self.parse_unary();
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

    fn parse_unary(&mut self) -> Expr {
        let op = match self.peek() {
            TokenKind::Plus => Some(UnaryOp::UAdd),
            TokenKind::Minus => Some(UnaryOp::USub),
            TokenKind::Tilde => Some(UnaryOp::Invert),
            _ => None,
        };
        if let Some(uop) = op {
            let start = self.advance().span.start;
            let operand = self.parse_unary();
            let end = operand.span.end;
            return Expr {
                kind: ExprKind::UnaryOp {
                    op: uop,
                    operand: Box::new(operand),
                },
                span: start..end,
            };
        }
        self.parse_power()
    }

    fn parse_power(&mut self) -> Expr {
        let base = self.parse_postfix();
        if self.eat(&TokenKind::DoubleStar) {
            let exp = self.parse_unary();
            let span = base.span.start..exp.span.end;
            return Expr {
                kind: ExprKind::BinOp {
                    left: Box::new(base),
                    op: BinOp::Pow,
                    right: Box::new(exp),
                },
                span,
            };
        }
        base
    }

    pub(super) fn parse_postfix(&mut self) -> Expr {
        let mut expr = self.parse_atom();
        loop {
            match self.peek() {
                TokenKind::Dot => {
                    self.advance();
                    let (attr, attr_span) = self.expect_ident("attribute name");
                    let span = expr.span.start..attr_span.end;
                    expr = Expr {
                        kind: ExprKind::Attribute {
                            value: Box::new(expr),
                            attr,
                            attr_span,
                        },
                        span,
                    };
                }
                TokenKind::LParen => {
                    self.advance();
                    let (args, keywords) = self.parse_call_arg_list();
                    let end = self.prev_span().end;
                    let span = expr.span.start..end;
                    expr = Expr {
                        kind: ExprKind::Call {
                            func: Box::new(expr),
                            args,
                            keywords,
                        },
                        span,
                    };
                }
                TokenKind::LBracket => {
                    self.advance();
                    let slice = self.parse_subscript_list();
                    self.expect(&TokenKind::RBracket, "`]`");
                    let end = self.prev_span().end;
                    let span = expr.span.start..end;
                    expr = Expr {
                        kind: ExprKind::Subscript {
                            value: Box::new(expr),
                            slice: Box::new(slice),
                        },
                        span,
                    };
                }
                _ => break,
            }
        }
        expr
    }

    pub(super) fn parse_call_arg_list(&mut self) -> (Vec<Expr>, Vec<Keyword>) {
        let mut args = Vec::new();
        let mut keywords = Vec::new();
        while !self.at_eof() && !matches!(self.peek(), TokenKind::RParen) {
            let before = self.pos;
            if self.eat(&TokenKind::DoubleStar) {
                let start = self.prev_span().start;
                let value = self.parse_expr();
                let end = value.span.end;
                keywords.push(Keyword {
                    name: None,
                    value,
                    span: start..end,
                });
            } else if self.eat(&TokenKind::Star) {
                let start = self.prev_span().start;
                let inner = self.parse_expr();
                let end = inner.span.end;
                args.push(Expr {
                    kind: ExprKind::Starred(Box::new(inner)),
                    span: start..end,
                });
            } else if matches!(self.peek(), TokenKind::Ident(_))
                && matches!(self.peek_at(1), TokenKind::Assign)
            {
                let tok = self.advance();
                let kname = match tok.kind {
                    TokenKind::Ident(s) => s,
                    _ => unreachable!(),
                };
                self.advance(); // `=`
                let value = self.parse_expr();
                let span = tok.span.start..value.span.end;
                keywords.push(Keyword {
                    name: Some(kname),
                    value,
                    span,
                });
            } else {
                let arg = self.parse_expr();
                // Sole generator expression argument: `func(x for x in xs)`
                if matches!(self.peek(), TokenKind::For) {
                    let start = arg.span.start;
                    let generators = self.parse_comprehensions();
                    let end = self.prev_span().end.max(start);
                    args.push(Expr {
                        kind: ExprKind::GeneratorExp {
                            elt: Box::new(arg),
                            generators,
                        },
                        span: start..end,
                    });
                } else {
                    args.push(arg);
                }
            }
            if !self.eat(&TokenKind::Comma) {
                if self.pos == before {
                    self.advance();
                }
                break;
            }
        }
        self.expect(&TokenKind::RParen, "`)`");
        (args, keywords)
    }

    fn parse_subscript_list(&mut self) -> Expr {
        let start = self.cur_span().start;
        let first = self.parse_slice_or_expr();
        if !self.eat(&TokenKind::Comma) {
            return first;
        }
        let mut elts = vec![first];
        while !self.at_eof() && !matches!(self.peek(), TokenKind::RBracket) {
            elts.push(self.parse_slice_or_expr());
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let end = self.prev_span().end.max(start);
        Expr {
            kind: ExprKind::Tuple(elts),
            span: start..end,
        }
    }

    fn parse_slice_or_expr(&mut self) -> Expr {
        let start = self.cur_span().start;
        if self.eat(&TokenKind::Star) {
            let inner = self.parse_expr();
            let end = inner.span.end;
            return Expr {
                kind: ExprKind::Starred(Box::new(inner)),
                span: start..end,
            };
        }
        let lower = if matches!(self.peek(), TokenKind::Colon) {
            None
        } else {
            Some(Box::new(self.parse_expr()))
        };
        if !self.eat(&TokenKind::Colon) {
            return *lower.expect("non-colon has expr");
        }
        let upper = if matches!(
            self.peek(),
            TokenKind::Colon | TokenKind::Comma | TokenKind::RBracket
        ) {
            None
        } else {
            Some(Box::new(self.parse_expr()))
        };
        let step = if self.eat(&TokenKind::Colon) {
            if matches!(self.peek(), TokenKind::Comma | TokenKind::RBracket) {
                None
            } else {
                Some(Box::new(self.parse_expr()))
            }
        } else {
            None
        };
        let end = self.prev_span().end.max(start);
        Expr {
            kind: ExprKind::Slice { lower, upper, step },
            span: start..end,
        }
    }
}

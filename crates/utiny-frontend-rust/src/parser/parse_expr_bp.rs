use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_expr_bp(&mut self, min_bp: u8, allow_struct: bool) -> Expr {
        if !self.check_depth() {
            return Expr {
                kind: ExprKind::Error,
                span: self.cur_span(),
                origin: self.cur_origin(),
            };
        }
        self.depth += 1;
        let mut lhs = self.parse_prefix_expr(allow_struct);

        loop {
            // Postfix / infix operators
            if self.at(&TokenKind::Question) {
                let start = lhs.span.start;
                let origin = lhs.origin.clone().or_else(|| self.cur_origin());
                self.advance();
                let end = self.prev_end(start);
                lhs = Expr {
                    kind: ExprKind::Try(Box::new(lhs)),
                    span: self.span_from(start, end),
                    origin,
                };
                continue;
            }
            if self.at(&TokenKind::Dot) {
                let start = lhs.span.start;
                let origin = lhs.origin.clone().or_else(|| self.cur_origin());
                self.advance();
                if self.eat_kw("await") {
                    let end = self.prev_end(start);
                    lhs = Expr {
                        kind: ExprKind::Await(Box::new(lhs)),
                        span: self.span_from(start, end),
                        origin,
                    };
                    continue;
                }
                if let TokenKind::IntLit { value, .. } = self.peek().kind.clone() {
                    self.advance();
                    let end = self.prev_end(start);
                    lhs = Expr {
                        kind: ExprKind::TupleIndex {
                            receiver: Box::new(lhs),
                            index: value as usize,
                        },
                        span: self.span_from(start, end),
                        origin,
                    };
                    continue;
                }
                if let Some((name, mspan)) = self.expect_ident("field or method name") {
                    let turbofish = if self.at(&TokenKind::ColonColon)
                        && self.peek_n(1).kind == TokenKind::Lt
                    {
                        self.advance();
                        self.parse_generic_args()
                    } else {
                        Vec::new()
                    };
                    if self.eat(&TokenKind::LParen) {
                        let args = self.parse_call_args();
                        let end = self.prev_end(start);
                        lhs = Expr {
                            kind: ExprKind::MethodCall {
                                receiver: Box::new(lhs),
                                method: name,
                                turbofish,
                                args,
                                method_span: mspan,
                            },
                            span: self.span_from(start, end),
                            origin,
                        };
                    } else {
                        let end = self.prev_end(start);
                        lhs = Expr {
                            kind: ExprKind::Field {
                                receiver: Box::new(lhs),
                                field: name,
                            },
                            span: self.span_from(start, end),
                            origin,
                        };
                    }
                }
                continue;
            }
            if self.at(&TokenKind::LParen) && !expr_is_block_like(&lhs.kind) {
                let start = lhs.span.start;
                let origin = lhs.origin.clone().or_else(|| self.cur_origin());
                self.advance();
                let args = self.parse_call_args();
                let end = self.prev_end(start);
                lhs = Expr {
                    kind: ExprKind::Call {
                        callee: Box::new(lhs),
                        args,
                    },
                    span: self.span_from(start, end),
                    origin,
                };
                continue;
            }
            if self.at(&TokenKind::LBracket) && !expr_is_block_like(&lhs.kind) {
                let start = lhs.span.start;
                let origin = lhs.origin.clone().or_else(|| self.cur_origin());
                self.advance();
                let idx = self.parse_expr(true);
                self.expect(&TokenKind::RBracket, "`]`");
                let end = self.prev_end(start);
                lhs = Expr {
                    kind: ExprKind::Index {
                        receiver: Box::new(lhs),
                        index: Box::new(idx),
                    },
                    span: self.span_from(start, end),
                    origin,
                };
                continue;
            }

            // Rust statement-boundary rule: after a block-like expression (`if`/`match`/
            // `loop`/`while`/`for`/block), infix operators and casts do NOT continue the
            // expression — a following operator starts a new expression/statement.
            if expr_is_block_like(&lhs.kind) {
                break;
            }

            // `as Type` cast (precedence 22)
            if self.at_kw("as") && min_bp <= 22 {
                let start = lhs.span.start;
                let origin = lhs.origin.clone().or_else(|| self.cur_origin());
                self.advance();
                let ty = self.parse_type_expr();
                let end = self.prev_end(start);
                lhs = Expr {
                    kind: ExprKind::Cast {
                        expr: Box::new(lhs),
                        ty,
                    },
                    span: self.span_from(start, end),
                    origin,
                };
                continue;
            }

            // Range operators `..` / `..=` (precedence 4)
            if (self.at(&TokenKind::DotDot) || self.at(&TokenKind::DotDotEq)) && min_bp <= 4 {
                let start = lhs.span.start;
                let origin = lhs.origin.clone().or_else(|| self.cur_origin());
                let inclusive = self.at(&TokenKind::DotDotEq);
                self.advance();
                let end_expr = if self.can_start_expr() {
                    Some(Box::new(self.parse_expr_bp(5, allow_struct)))
                } else {
                    None
                };
                let end = self.prev_end(start);
                lhs = Expr {
                    kind: ExprKind::Range {
                        start: Some(Box::new(lhs)),
                        end: end_expr,
                        inclusive,
                    },
                    span: self.span_from(start, end),
                    origin,
                };
                continue;
            }

            // Assignment operators (right-associative, precedence 2)
            if let Some(assign_op) = self.peek_assign_op() {
                if min_bp <= 2 {
                    let start = lhs.span.start;
                    let origin = lhs.origin.clone().or_else(|| self.cur_origin());
                    self.advance();
                    let rhs = self.parse_expr_bp(2, allow_struct);
                    let end = self.prev_end(start);
                    lhs = Expr {
                        kind: ExprKind::Assign {
                            op: assign_op,
                            lhs: Box::new(lhs),
                            rhs: Box::new(rhs),
                        },
                        span: self.span_from(start, end),
                        origin,
                    };
                    continue;
                }
            }

            // Standard binary operators
            let Some((op, l_bp, r_bp)) = self.peek_bin_op() else {
                break;
            };
            if l_bp < min_bp {
                break;
            }
            let start = lhs.span.start;
            let origin = lhs.origin.clone().or_else(|| self.cur_origin());
            self.advance();
            let rhs = self.parse_expr_bp(r_bp, allow_struct);
            let end = self.prev_end(start);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: self.span_from(start, end),
                origin,
            };
        }

        self.depth -= 1;
        lhs
    }

    fn peek_assign_op(&self) -> Option<Option<BinOp>> {
        if self.pending_gt {
            return None;
        }
        match self.peek().kind {
            TokenKind::Eq => Some(None),
            TokenKind::PlusEq => Some(Some(BinOp::Add)),
            TokenKind::MinusEq => Some(Some(BinOp::Sub)),
            TokenKind::StarEq => Some(Some(BinOp::Mul)),
            TokenKind::SlashEq => Some(Some(BinOp::Div)),
            TokenKind::PercentEq => Some(Some(BinOp::Rem)),
            TokenKind::AmpEq => Some(Some(BinOp::BitAnd)),
            TokenKind::PipeEq => Some(Some(BinOp::BitOr)),
            TokenKind::CaretEq => Some(Some(BinOp::BitXor)),
            TokenKind::ShlEq => Some(Some(BinOp::Shl)),
            TokenKind::ShrEq => Some(Some(BinOp::Shr)),
            _ => None,
        }
    }

    fn peek_bin_op(&self) -> Option<(BinOp, u8, u8)> {
        if self.pending_gt {
            return None;
        }
        let (op, prec) = match self.peek().kind {
            TokenKind::OrOr => (BinOp::Or, 6),
            TokenKind::AndAnd => (BinOp::And, 8),
            TokenKind::EqEq => (BinOp::Eq, 10),
            TokenKind::NotEq => (BinOp::Ne, 10),
            TokenKind::Lt => (BinOp::Lt, 10),
            TokenKind::Le => (BinOp::Le, 10),
            TokenKind::Gt => (BinOp::Gt, 10),
            TokenKind::Ge => (BinOp::Ge, 10),
            TokenKind::Pipe => (BinOp::BitOr, 12),
            TokenKind::Caret => (BinOp::BitXor, 14),
            TokenKind::Amp => (BinOp::BitAnd, 16),
            TokenKind::Shl => (BinOp::Shl, 18),
            TokenKind::Shr => (BinOp::Shr, 18),
            TokenKind::Plus => (BinOp::Add, 20),
            TokenKind::Minus => (BinOp::Sub, 20),
            TokenKind::Star => (BinOp::Mul, 24),
            TokenKind::Slash => (BinOp::Div, 24),
            TokenKind::Percent => (BinOp::Rem, 24),
            _ => return None,
        };
        Some((op, prec, prec + 1))
    }

    pub(super) fn can_start_expr(&self) -> bool {
        if self.at_eof() {
            return false;
        }
        !matches!(
            self.peek().kind,
            TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::RBrace
                | TokenKind::Comma
                | TokenKind::Semi
                | TokenKind::Colon
                | TokenKind::FatArrow
                | TokenKind::Eq
        )
    }
}

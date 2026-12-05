use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_assign_or_expr_stmt(&mut self) -> Stmt {
        let start = self.cur_span().start;
        let first = self.parse_star_expressions_or_yield();

        // Annotated assignment: `target: ann [= val]`
        if self.eat(&TokenKind::Colon) {
            let annotation = self.parse_expr();
            let value = if self.eat(&TokenKind::Assign) {
                Some(self.parse_star_expressions_or_yield())
            } else {
                None
            };
            let end = self.prev_span().end.max(start);
            return Stmt {
                kind: StmtKind::AnnAssign {
                    target: first,
                    annotation,
                    value,
                },
                span: start..end,
            };
        }

        // Augmented assignment: `target += val`
        if let Some(op) = self.eat_aug_assign_op() {
            let value = self.parse_star_expressions_or_yield();
            let end = self.prev_span().end.max(start);
            return Stmt {
                kind: StmtKind::AugAssign {
                    target: first,
                    op,
                    value,
                },
                span: start..end,
            };
        }

        // Chained assignment: `t1 = t2 = ... = val`
        if self.eat(&TokenKind::Assign) {
            let mut targets = vec![first];
            loop {
                let rhs = self.parse_star_expressions_or_yield();
                if self.eat(&TokenKind::Assign) {
                    targets.push(rhs);
                } else {
                    let end = self.prev_span().end.max(start);
                    return Stmt {
                        kind: StmtKind::Assign {
                            targets,
                            value: rhs,
                        },
                        span: start..end,
                    };
                }
            }
        }

        let end = first.span.end;
        Stmt {
            kind: StmtKind::Expr(first),
            span: start..end,
        }
    }

    fn eat_aug_assign_op(&mut self) -> Option<BinOp> {
        let op = match self.peek() {
            TokenKind::PlusEq => BinOp::Add,
            TokenKind::MinusEq => BinOp::Sub,
            TokenKind::StarEq => BinOp::Mult,
            TokenKind::AtEq => BinOp::MatMult,
            TokenKind::SlashEq => BinOp::Div,
            TokenKind::DoubleSlashEq => BinOp::FloorDiv,
            TokenKind::PercentEq => BinOp::Mod,
            TokenKind::DoubleStarEq => BinOp::Pow,
            TokenKind::LShiftEq => BinOp::LShift,
            TokenKind::RShiftEq => BinOp::RShift,
            TokenKind::AmpEq => BinOp::BitAnd,
            TokenKind::PipeEq => BinOp::BitOr,
            TokenKind::CaretEq => BinOp::BitXor,
            _ => return None,
        };
        self.advance();
        Some(op)
    }

    pub(super) fn parse_star_targets(&mut self) -> Expr {
        let start = self.cur_span().start;
        let first = self.parse_star_target_item();
        if !self.eat(&TokenKind::Comma) {
            return first;
        }
        let mut elts = vec![first];
        while !matches!(
            self.peek(),
            TokenKind::In
                | TokenKind::Assign
                | TokenKind::Colon
                | TokenKind::Newline
                | TokenKind::Eof
        ) {
            elts.push(self.parse_star_target_item());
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

    fn parse_star_target_item(&mut self) -> Expr {
        if self.eat(&TokenKind::Star) {
            let start = self.prev_span().start;
            let inner = self.parse_single_target();
            let end = inner.span.end;
            Expr {
                kind: ExprKind::Starred(Box::new(inner)),
                span: start..end,
            }
        } else {
            self.parse_single_target()
        }
    }

    pub(super) fn parse_single_target(&mut self) -> Expr {
        self.parse_postfix()
    }

    fn parse_star_expressions_or_yield(&mut self) -> Expr {
        if matches!(self.peek(), TokenKind::Yield) {
            return self.parse_yield();
        }
        self.parse_star_expressions()
    }

    pub(super) fn parse_yield(&mut self) -> Expr {
        let start = self.cur_span().start;
        self.advance(); // `yield`
        if self.eat(&TokenKind::From) {
            let val = self.parse_expr();
            let end = val.span.end;
            return Expr {
                kind: ExprKind::YieldFrom(Box::new(val)),
                span: start..end,
            };
        }
        if matches!(
            self.peek(),
            TokenKind::Newline
                | TokenKind::Semi
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::RBrace
                | TokenKind::Comma
                | TokenKind::Eof
                | TokenKind::Dedent
        ) {
            let end = self.prev_span().end;
            return Expr {
                kind: ExprKind::Yield(None),
                span: start..end,
            };
        }
        let val = self.parse_star_expressions();
        let end = val.span.end;
        Expr {
            kind: ExprKind::Yield(Some(Box::new(val))),
            span: start..end,
        }
    }

    pub(super) fn parse_star_expressions(&mut self) -> Expr {
        let start = self.cur_span().start;
        let first = self.parse_star_or_named_expr();
        if !self.eat(&TokenKind::Comma) {
            return first;
        }
        let mut elts = vec![first];
        while !matches!(
            self.peek(),
            TokenKind::Newline
                | TokenKind::Semi
                | TokenKind::Assign
                | TokenKind::Colon
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::RBrace
                | TokenKind::Eof
                | TokenKind::Dedent
                | TokenKind::PlusEq
                | TokenKind::MinusEq
                | TokenKind::StarEq
                | TokenKind::SlashEq
                | TokenKind::DoubleSlashEq
                | TokenKind::PercentEq
                | TokenKind::DoubleStarEq
                | TokenKind::AmpEq
                | TokenKind::PipeEq
                | TokenKind::CaretEq
                | TokenKind::LShiftEq
                | TokenKind::RShiftEq
                | TokenKind::AtEq
        ) {
            elts.push(self.parse_star_or_named_expr());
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

    pub(super) fn parse_star_or_named_expr(&mut self) -> Expr {
        if self.eat(&TokenKind::Star) {
            let start = self.prev_span().start;
            let inner = self.parse_bitor();
            let end = inner.span.end;
            Expr {
                kind: ExprKind::Starred(Box::new(inner)),
                span: start..end,
            }
        } else {
            self.parse_named_expr()
        }
    }

    pub(super) fn parse_expr(&mut self) -> Expr {
        self.parse_named_expr()
    }

    fn parse_named_expr(&mut self) -> Expr {
        if self.depth >= MAX_PARSE_DEPTH {
            let sp = self.cur_span();
            self.err_syntax(
                sp.clone(),
                "maximum expression nesting depth exceeded",
                "simplify expression",
            );
            return Expr {
                kind: ExprKind::Constant(Constant::None),
                span: sp,
            };
        }
        self.depth += 1;
        let res = if matches!(self.peek(), TokenKind::Ident(_))
            && matches!(self.peek_at(1), TokenKind::ColonEqual)
        {
            let tok = self.advance();
            let target = match tok.kind {
                TokenKind::Ident(s) => s,
                _ => unreachable!(),
            };
            let target_span = tok.span;
            self.advance(); // `:=`
            let value = self.parse_named_expr();
            let end = value.span.end;
            Expr {
                kind: ExprKind::NamedExpr {
                    target,
                    target_span: target_span.clone(),
                    value: Box::new(value),
                },
                span: target_span.start..end,
            }
        } else {
            self.parse_conditional()
        };
        self.depth -= 1;
        res
    }
}

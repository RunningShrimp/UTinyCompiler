use super::*;

impl<'a> Parser<'a> {
    pub(super) fn looks_like_struct_literal(&self) -> bool {
        // After `{`: empty `{}`, `..expr`, `ident :`, or `ident ,` or `ident }`
        match &self.peek_n(1).kind {
            TokenKind::RBrace | TokenKind::DotDot => true,
            TokenKind::Ident(name) if !is_rust_keyword(name) => matches!(
                self.peek_n(2).kind,
                TokenKind::Colon | TokenKind::Comma | TokenKind::RBrace
            ),
            _ => false,
        }
    }

    pub(super) fn parse_labeled_expr(
        &mut self,
        label: Option<String>,
        start: usize,
        origin: Option<Arc<MacroOrigin>>,
    ) -> Expr {
        if self.eat_kw("loop") {
            let body = self.parse_block();
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::Loop { label, body },
                span: self.span_from(start, end),
                origin,
            };
        }
        if self.eat_kw("while") {
            if self.eat_kw("let") {
                let pat = self.parse_pattern();
                self.expect(&TokenKind::Eq, "`=`");
                let scrutinee = self.parse_expr(false);
                let body = self.parse_block();
                let end = self.prev_end(start);
                return Expr {
                    kind: ExprKind::WhileLet {
                        label,
                        pat,
                        scrutinee: Box::new(scrutinee),
                        body,
                    },
                    span: self.span_from(start, end),
                    origin,
                };
            }
            let cond = self.parse_expr(false);
            let body = self.parse_block();
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::While {
                    label,
                    cond: Box::new(cond),
                    body,
                },
                span: self.span_from(start, end),
                origin,
            };
        }
        if self.eat_kw("for") {
            let pat = self.parse_pattern();
            if !self.eat_kw("in") {
                self.syntax_error(
                    "expected `in` in `for` loop",
                    self.cur_span(),
                    "write `for item in iterable { ... }`",
                );
            }
            let iter = self.parse_expr(false);
            let body = self.parse_block();
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::For {
                    label,
                    pat,
                    iter: Box::new(iter),
                    body,
                },
                span: self.span_from(start, end),
                origin,
            };
        }
        let block = self.parse_block();
        let end = self.prev_end(start);
        Expr {
            kind: ExprKind::Block { label, block },
            span: self.span_from(start, end),
            origin,
        }
    }

    pub(super) fn parse_if_expr(&mut self, start: usize, origin: Option<Arc<MacroOrigin>>) -> Expr {
        self.eat_kw("if");
        if self.eat_kw("let") {
            let pat = self.parse_pattern();
            self.expect(&TokenKind::Eq, "`=`");
            let scrutinee = self.parse_expr(false);
            let then_block = self.parse_block();
            let else_branch = if self.eat_kw("else") {
                if self.at_kw("if") {
                    let es = self.cur_span().start;
                    let eo = self.cur_origin();
                    Some(Box::new(self.parse_if_expr(es, eo)))
                } else {
                    let b = self.parse_block();
                    let sp = b.span.clone();
                    Some(Box::new(Expr {
                        kind: ExprKind::Block {
                            label: None,
                            block: b,
                        },
                        span: sp,
                        origin: origin.clone(),
                    }))
                }
            } else {
                None
            };
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::IfLet {
                    pat,
                    scrutinee: Box::new(scrutinee),
                    then_block,
                    else_branch,
                },
                span: self.span_from(start, end),
                origin,
            };
        }

        let cond = self.parse_expr(false);
        let then_block = self.parse_block();
        let else_branch = if self.eat_kw("else") {
            if self.at_kw("if") {
                let es = self.cur_span().start;
                let eo = self.cur_origin();
                Some(Box::new(self.parse_if_expr(es, eo)))
            } else {
                let b = self.parse_block();
                let sp = b.span.clone();
                Some(Box::new(Expr {
                    kind: ExprKind::Block {
                        label: None,
                        block: b,
                    },
                    span: sp,
                    origin: origin.clone(),
                }))
            }
        } else {
            None
        };
        let end = self.prev_end(start);
        Expr {
            kind: ExprKind::If {
                cond: Box::new(cond),
                then_block,
                else_branch,
            },
            span: self.span_from(start, end),
            origin,
        }
    }

    pub(super) fn parse_match_expr(
        &mut self,
        start: usize,
        origin: Option<Arc<MacroOrigin>>,
    ) -> Expr {
        self.eat_kw("match");
        let scrutinee = self.parse_expr(false);
        self.expect(&TokenKind::LBrace, "`{`");
        let mut arms = Vec::new();
        while !self.at_eof() && !self.at(&TokenKind::RBrace) {
            let before = self.pos;
            let astart = self.cur_span().start;
            let pat = self.parse_pattern();
            let guard = if self.eat_kw("if") {
                Some(self.parse_expr(true))
            } else {
                None
            };
            self.expect(&TokenKind::FatArrow, "`=>`");
            let body = self.parse_expr(true);
            let is_blk = expr_is_block_like(&body.kind);
            if !self.eat(&TokenKind::Comma) && !is_blk && !self.at(&TokenKind::RBrace) {
                self.syntax_error(
                    "expected `,` after match arm",
                    self.cur_span(),
                    "separate match arms with `,`",
                );
            }
            let aend = self.prev_end(astart);
            arms.push(MatchArm {
                pat,
                guard,
                body,
                span: self.span_from(astart, aend),
            });
            if self.pos == before && !self.at(&TokenKind::RBrace) {
                self.advance();
            }
        }
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.prev_end(start);
        Expr {
            kind: ExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms,
            },
            span: self.span_from(start, end),
            origin,
        }
    }

    pub(super) fn parse_closure_expr(
        &mut self,
        start: usize,
        origin: Option<Arc<MacroOrigin>>,
        allow_struct: bool,
    ) -> Expr {
        let is_move = self.eat_kw("move");
        let mut params = Vec::new();
        if self.eat(&TokenKind::OrOr) {
            // zero-parameter closure `|| ...`
        } else {
            self.expect(&TokenKind::Pipe, "`|`");
            while !self.at_eof() && !self.at(&TokenKind::Pipe) {
                let pstart = self.cur_span().start;
                let pat = self.parse_pattern_mode(false);
                let ty = if self.eat(&TokenKind::Colon) {
                    Some(self.parse_type_expr())
                } else {
                    None
                };
                let pend = self.prev_end(pstart);
                params.push((pat, ty, self.span_from(pstart, pend)));
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::Pipe, "`|`");
        }
        let ret_ty = if self.eat(&TokenKind::Arrow) {
            Some(self.parse_type_expr())
        } else {
            None
        };
        let body = if ret_ty.is_some() {
            let b = self.parse_block();
            let sp = b.span.clone();
            Expr {
                kind: ExprKind::Block {
                    label: None,
                    block: b,
                },
                span: sp,
                origin: origin.clone(),
            }
        } else {
            self.parse_expr(allow_struct)
        };
        let end = self.prev_end(start);
        Expr {
            kind: ExprKind::Closure {
                is_move,
                params,
                ret_ty,
                body: Box::new(body),
            },
            span: self.span_from(start, end),
            origin,
        }
    }
}

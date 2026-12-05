use super::*;

impl<'a> Parser<'a> {
    pub(super) fn try_parse_pattern_lit(&mut self) -> Option<LitExpr> {
        if self.at(&TokenKind::Minus) {
            match &self.peek_n(1).kind {
                TokenKind::IntLit { value, suffix, .. } => {
                    let v = -(*value as i128);
                    let suf = suffix.clone();
                    self.advance();
                    self.advance();
                    return Some(LitExpr::Int {
                        value: v,
                        suffix: suf,
                    });
                }
                TokenKind::FloatLit {
                    value_bits, suffix, ..
                } => {
                    let f = -f64::from_bits(*value_bits);
                    let suf = suffix.clone();
                    self.advance();
                    self.advance();
                    return Some(LitExpr::Float {
                        bits: f.to_bits(),
                        suffix: suf,
                    });
                }
                _ => return None,
            }
        }
        match &self.peek().kind {
            TokenKind::IntLit { value, suffix, .. } => {
                let v = *value as i128;
                let suf = suffix.clone();
                self.advance();
                Some(LitExpr::Int {
                    value: v,
                    suffix: suf,
                })
            }
            TokenKind::FloatLit {
                value_bits, suffix, ..
            } => {
                let b = *value_bits;
                let suf = suffix.clone();
                self.advance();
                Some(LitExpr::Float {
                    bits: b,
                    suffix: suf,
                })
            }
            TokenKind::CharLit(c) => {
                let ch = *c;
                self.advance();
                Some(LitExpr::Char(ch))
            }
            TokenKind::ByteLit(b) => {
                let byte = *b;
                self.advance();
                Some(LitExpr::Byte(byte))
            }
            TokenKind::StrLit(s) => {
                let st = s.clone();
                self.advance();
                Some(LitExpr::Str(st))
            }
            TokenKind::ByteStrLit(bs) => {
                let v = bs.clone();
                self.advance();
                Some(LitExpr::ByteStr(v))
            }
            TokenKind::Ident(s) if s == "true" => {
                self.advance();
                Some(LitExpr::Bool(true))
            }
            TokenKind::Ident(s) if s == "false" => {
                self.advance();
                Some(LitExpr::Bool(false))
            }
            _ => None,
        }
    }

    pub(super) fn parse_block(&mut self) -> Block {
        let start = self.cur_span().start;
        self.expect(&TokenKind::LBrace, "`{`");
        let mut stmts = Vec::new();
        let mut tail = None;
        while !self.at_eof() && !self.at(&TokenKind::RBrace) {
            let before = self.pos;
            if self.eat(&TokenKind::Semi) {
                continue;
            }
            if self.at_kw("let") {
                let s = self.parse_let_stmt();
                stmts.push(s);
            } else if self.is_local_item_start() {
                let is = self.cur_span().start;
                if let Some(it) = self.parse_item() {
                    if !is_cfg_test_disabled(&it.attrs) {
                        let ie = self.prev_end(is);
                        stmts.push(Stmt {
                            kind: StmtKind::Item(Box::new(it)),
                            span: self.span_from(is, ie),
                        });
                    }
                }
            } else {
                let es = self.cur_span().start;
                let expr = self.parse_expr(true);
                let has_semi = self.eat(&TokenKind::Semi);
                let is_block_like = expr_is_block_like(&expr.kind);
                if !has_semi && self.at(&TokenKind::RBrace) {
                    tail = Some(Box::new(expr));
                    break;
                }
                if !has_semi && !is_block_like && !self.at(&TokenKind::RBrace) {
                    self.syntax_error(
                        format!(
                            "expected `;` after statement, found `{}`",
                            self.peek().display_text()
                        ),
                        self.cur_span(),
                        "terminate the statement with `;`",
                    );
                }
                let ee = self.prev_end(es);
                stmts.push(Stmt {
                    kind: StmtKind::Expr { expr, has_semi },
                    span: self.span_from(es, ee),
                });
            }
            if self.pos == before && !self.at(&TokenKind::RBrace) {
                self.advance();
            }
        }
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.prev_end(start);
        Block {
            stmts,
            tail,
            span: self.span_from(start, end),
        }
    }

    fn is_local_item_start(&self) -> bool {
        if self.at(&TokenKind::Pound) && self.peek_n(1).kind == TokenKind::LBracket {
            return true;
        }
        if self.at_kw("use")
            || self.at_kw("struct")
            || self.at_kw("enum")
            || self.at_kw("trait")
            || self.at_kw("impl")
            || self.at_kw("type")
            || self.at_kw("const")
            || self.at_kw("static")
            || self.at_kw("mod")
            || self.at_kw("pub")
            || self.at_fn_start()
        {
            return true;
        }
        false
    }

    fn parse_let_stmt(&mut self) -> Stmt {
        let start = self.cur_span().start;
        self.eat_kw("let");
        let pat = self.parse_pattern();
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type_expr())
        } else {
            None
        };
        let init = if self.eat(&TokenKind::Eq) {
            Some(self.parse_expr(true))
        } else {
            None
        };
        let else_block = if self.eat_kw("else") {
            Some(self.parse_block())
        } else {
            None
        };
        self.expect(&TokenKind::Semi, "`;`");
        let end = self.prev_end(start);
        Stmt {
            kind: StmtKind::Let {
                pat,
                ty,
                init,
                else_block,
            },
            span: self.span_from(start, end),
        }
    }

    pub(super) fn parse_expr(&mut self, allow_struct: bool) -> Expr {
        self.parse_expr_bp(0, allow_struct)
    }
}

use super::stmt_attr_dispatch::stmt_attrs_followed_by_item;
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
            let mut pending_attrs: Vec<Attr> = Vec::new();
            if self.at(&TokenKind::Pound)
                && self.peek_n(1).kind == TokenKind::LBracket
                && !stmt_attrs_followed_by_item(self)
            {
                pending_attrs = self.parse_outer_attrs();
            }
            if self.at_kw("let") {
                let s = self.parse_let_stmt();
                if !is_cfg_test_disabled(&pending_attrs) {
                    stmts.push(s);
                }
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
                if !is_cfg_test_disabled(&pending_attrs) {
                    stmts.push(Stmt {
                        kind: StmtKind::Expr { expr, has_semi },
                        span: self.span_from(es, ee),
                    });
                }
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

#[cfg(test)]
mod fix09_stmt_attr_tests {
    use super::super::max_parse_depth::MAX_PARSE_DEPTH;
    use super::*;
    use utiny_frontends_common::DepthGuard;

    /// Parses `src` as a block and returns (statement count, has tail, no syntax errors).
    fn parse_block_from(src: &str) -> (usize, bool, bool) {
        let limits = utiny_core::diagnostic::DiagnosticLimits::default();
        let mut bag = utiny_core::diagnostic_bag::DiagnosticBag::new(limits);
        let toks = crate::lexer::lex_file("probe.rs", src, &mut bag);
        let mut p = Parser {
            file: "probe.rs".to_owned(),
            tokens: toks,
            pos: 0,
            pending_gt: false,
            depth: DepthGuard::new(MAX_PARSE_DEPTH),
            recovery_steps: 0,
            max_recovery_steps: limits.max_recovery_steps,
            bag: &mut bag,
        };
        let block = p.parse_block();
        (block.stmts.len(), block.tail.is_some(), !bag.has_errors())
    }

    #[test]
    fn fix09_cfg_attr_on_expr_statement_is_not_item() {
        let (stmts, tail, clean) = parse_block_from("{ #[cfg(feature = \"std\")] x += 1; }");
        assert!(
            clean,
            "statement-level #[cfg] must not be parsed as an item"
        );
        assert_eq!(stmts, 1);
        assert!(!tail);
    }

    #[test]
    fn fix09_cfg_attr_on_let_statement() {
        let (stmts, _tail, clean) = parse_block_from("{ #[cfg(feature = \"std\")] let y = 2; y; }");
        assert!(clean);
        assert_eq!(stmts, 2);
    }

    #[test]
    fn fix09_cfg_test_expr_statement_dropped() {
        let (stmts, _tail, clean) = parse_block_from("{ #[cfg(test)] x += 1; y; }");
        assert!(clean);
        assert_eq!(stmts, 1, "cfg(test)-disabled statement must be dropped");
    }

    #[test]
    fn fix09_attr_annotated_local_item_still_works() {
        let (stmts, _tail, clean) = parse_block_from("{ #[cfg(test)] fn f() {} x; }");
        assert!(clean);
        assert_eq!(stmts, 1, "local item behind attrs keeps the item path");
    }

    #[test]
    fn fix09_minimal_repro_block() {
        let (stmts, _tail, clean) =
            parse_block_from("{ let mut x = 1; #[cfg(feature = \"std\")] x += 1; let _ = x; }");
        assert!(clean);
        assert_eq!(stmts, 3);
    }

    #[test]
    fn fix09_stacked_attrs_on_statement() {
        let (stmts, _tail, clean) =
            parse_block_from("{ #[cfg(feature = \"std\")] #[allow(dead_code)] z; }");
        assert!(clean);
        assert_eq!(stmts, 1);
    }
}

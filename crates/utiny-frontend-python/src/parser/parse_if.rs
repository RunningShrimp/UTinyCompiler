use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_if(&mut self) -> Stmt {
        let start = self.cur_span().start;
        self.advance(); // `if` or `elif`
        let test = self.parse_expr();
        self.expect_colon("`if` condition");
        let body = self.parse_suite();
        let orelse = if matches!(self.peek(), TokenKind::Elif) {
            vec![self.parse_if()]
        } else if self.eat(&TokenKind::Else) {
            self.expect_colon("`else`");
            self.parse_suite()
        } else {
            Vec::new()
        };
        let end = self.prev_span().end.max(start);
        Stmt {
            kind: StmtKind::If { test, body, orelse },
            span: start..end,
        }
    }

    pub(super) fn parse_while(&mut self) -> Stmt {
        let start = self.cur_span().start;
        self.advance(); // `while`
        let test = self.parse_expr();
        self.expect_colon("`while` condition");
        let body = self.parse_suite();
        let orelse = if self.eat(&TokenKind::Else) {
            self.expect_colon("`else`");
            self.parse_suite()
        } else {
            Vec::new()
        };
        let end = self.prev_span().end.max(start);
        Stmt {
            kind: StmtKind::While { test, body, orelse },
            span: start..end,
        }
    }

    pub(super) fn parse_for(&mut self) -> Stmt {
        let start = self.cur_span().start;
        self.advance(); // `for`
        let target = self.parse_star_targets();
        self.expect(&TokenKind::In, "`in`");
        let iter = self.parse_star_expressions();
        self.expect_colon("`for` header");
        let body = self.parse_suite();
        let orelse = if self.eat(&TokenKind::Else) {
            self.expect_colon("`else`");
            self.parse_suite()
        } else {
            Vec::new()
        };
        let end = self.prev_span().end.max(start);
        Stmt {
            kind: StmtKind::For {
                target,
                iter,
                body,
                orelse,
            },
            span: start..end,
        }
    }

    pub(super) fn parse_with(&mut self) -> Stmt {
        let start = self.cur_span().start;
        self.advance(); // `with`
        let mut items = Vec::new();
        // Support parenthesized multi-item `with (a as x, b as y):`
        let paren_multi =
            matches!(self.peek(), TokenKind::LParen) && self.looks_like_paren_with_items();
        if paren_multi {
            self.advance(); // `(`
            while !self.at_eof() && !matches!(self.peek(), TokenKind::RParen) {
                let context_expr = self.parse_expr();
                let optional_vars = if self.eat(&TokenKind::As) {
                    Some(self.parse_single_target())
                } else {
                    None
                };
                items.push(WithItem {
                    context_expr,
                    optional_vars,
                });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RParen, "`)`");
        } else {
            loop {
                let context_expr = self.parse_expr();
                let optional_vars = if self.eat(&TokenKind::As) {
                    Some(self.parse_single_target())
                } else {
                    None
                };
                items.push(WithItem {
                    context_expr,
                    optional_vars,
                });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
        }
        self.expect_colon("`with` header");
        let body = self.parse_suite();
        let end = self.prev_span().end.max(start);
        Stmt {
            kind: StmtKind::With { items, body },
            span: start..end,
        }
    }

    fn looks_like_paren_with_items(&self) -> bool {
        let mut i = self.pos + 1;
        let mut depth = 1usize;
        while i < self.tokens.len() && depth > 0 {
            match self.tokens[i].kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        return matches!(
                            self.tokens.get(i + 1).map(|t| &t.kind),
                            Some(TokenKind::Colon)
                        );
                    }
                }
                TokenKind::As if depth == 1 => return true,
                TokenKind::Eof => return false,
                _ => {}
            }
            i += 1;
        }
        false
    }

    pub(super) fn parse_try(&mut self) -> Stmt {
        let start = self.cur_span().start;
        self.advance(); // `try`
        self.expect_colon("`try`");
        let body = self.parse_suite();
        let mut handlers = Vec::new();
        let mut seen_bare_except = false;
        while matches!(self.peek(), TokenKind::Except) {
            let h_start = self.cur_span().start;
            self.advance();
            let _ = self.eat(&TokenKind::Star); // PEP 654 `except*` tolerance
            let (typ, name) = if !matches!(
                self.peek(),
                TokenKind::Colon | TokenKind::Newline | TokenKind::Eof
            ) {
                let t = self.parse_expr();
                let n = if self.eat(&TokenKind::As) {
                    Some(self.expect_ident("exception binding name"))
                } else {
                    None
                };
                if seen_bare_except {
                    self.err_syntax(
                        t.span.clone(),
                        "default `except:` must be last",
                        "place bare `except:` after all typed `except` clauses",
                    );
                }
                (Some(t), n)
            } else {
                seen_bare_except = true;
                (None, None)
            };
            self.expect_colon("`except`");
            let h_body = self.parse_suite();
            let h_end = self.prev_span().end.max(h_start);
            handlers.push(ExceptHandler {
                typ,
                name,
                body: h_body,
                span: h_start..h_end,
            });
        }
        let orelse = if self.eat(&TokenKind::Else) {
            self.expect_colon("`else`");
            self.parse_suite()
        } else {
            Vec::new()
        };
        let finalbody = if self.eat(&TokenKind::Finally) {
            self.expect_colon("`finally`");
            self.parse_suite()
        } else {
            Vec::new()
        };
        if handlers.is_empty() && finalbody.is_empty() {
            self.err_syntax(
                start..self.prev_span().end.max(start),
                "`try` statement requires at least one `except` or `finally` clause",
                "add an `except` or `finally` block",
            );
        }
        let end = self.prev_span().end.max(start);
        Stmt {
            kind: StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            },
            span: start..end,
        }
    }

    pub(super) fn parse_simple_stmt_line(&mut self, out: &mut Vec<Stmt>) {
        loop {
            if matches!(
                self.peek(),
                TokenKind::Newline | TokenKind::Eof | TokenKind::Dedent
            ) {
                break;
            }
            if self.eat(&TokenKind::Semi) {
                continue;
            }
            let stmt = self.parse_simple_stmt();
            out.push(stmt);
            if !self.eat(&TokenKind::Semi) {
                break;
            }
        }
        if !matches!(
            self.peek(),
            TokenKind::Newline | TokenKind::Eof | TokenKind::Dedent
        ) {
            let sp = self.cur_span();
            self.err_syntax(
                sp,
                "unexpected trailing tokens on statement line",
                "separate statements with `;` or a newline",
            );
            self.sync_to_stmt();
        } else {
            self.eat(&TokenKind::Newline);
        }
    }
}

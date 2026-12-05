use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_simple_stmt(&mut self) -> Stmt {
        let start = self.cur_span().start;
        match self.peek() {
            TokenKind::Pass => {
                let sp = self.advance().span;
                Stmt {
                    kind: StmtKind::Pass,
                    span: sp,
                }
            }
            TokenKind::Break => {
                let sp = self.advance().span;
                Stmt {
                    kind: StmtKind::Break,
                    span: sp,
                }
            }
            TokenKind::Continue => {
                let sp = self.advance().span;
                Stmt {
                    kind: StmtKind::Continue,
                    span: sp,
                }
            }
            TokenKind::Return => {
                self.advance();
                let val = if matches!(
                    self.peek(),
                    TokenKind::Newline | TokenKind::Semi | TokenKind::Eof | TokenKind::Dedent
                ) {
                    None
                } else {
                    Some(self.parse_star_expressions())
                };
                let end = self.prev_span().end.max(start);
                Stmt {
                    kind: StmtKind::Return(val),
                    span: start..end,
                }
            }
            TokenKind::Raise => {
                self.advance();
                let (exc, cause) = if matches!(
                    self.peek(),
                    TokenKind::Newline | TokenKind::Semi | TokenKind::Eof | TokenKind::Dedent
                ) {
                    (None, None)
                } else {
                    let e = self.parse_expr();
                    let c = if self.eat(&TokenKind::From) {
                        Some(self.parse_expr())
                    } else {
                        None
                    };
                    (Some(e), c)
                };
                let end = self.prev_span().end.max(start);
                Stmt {
                    kind: StmtKind::Raise { exc, cause },
                    span: start..end,
                }
            }
            TokenKind::Del => {
                self.advance();
                let mut targets = Vec::new();
                loop {
                    targets.push(self.parse_single_target());
                    if !self.eat(&TokenKind::Comma)
                        || matches!(
                            self.peek(),
                            TokenKind::Newline | TokenKind::Semi | TokenKind::Eof
                        )
                    {
                        break;
                    }
                }
                let end = self.prev_span().end.max(start);
                Stmt {
                    kind: StmtKind::Delete(targets),
                    span: start..end,
                }
            }
            TokenKind::Assert => {
                self.advance();
                let test = self.parse_expr();
                let msg = if self.eat(&TokenKind::Comma) {
                    Some(self.parse_expr())
                } else {
                    None
                };
                let end = self.prev_span().end.max(start);
                Stmt {
                    kind: StmtKind::Assert { test, msg },
                    span: start..end,
                }
            }
            TokenKind::Global => {
                self.advance();
                let mut names = Vec::new();
                loop {
                    names.push(self.expect_ident("global variable name"));
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let end = self.prev_span().end.max(start);
                Stmt {
                    kind: StmtKind::Global(names),
                    span: start..end,
                }
            }
            TokenKind::Nonlocal => {
                self.advance();
                let mut names = Vec::new();
                loop {
                    names.push(self.expect_ident("nonlocal variable name"));
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let end = self.prev_span().end.max(start);
                Stmt {
                    kind: StmtKind::Nonlocal(names),
                    span: start..end,
                }
            }
            TokenKind::Import => self.parse_import(),
            TokenKind::From => self.parse_import_from(),
            TokenKind::Ident(s) if s == "type" && self.looks_like_type_alias() => {
                self.advance(); // `type`
                let (name, name_span) = self.expect_ident("type alias name");
                let type_params = self.parse_type_params();
                self.expect(&TokenKind::Assign, "`=`");
                let value = self.parse_expr();
                let end = self.prev_span().end.max(start);
                Stmt {
                    kind: StmtKind::TypeAlias {
                        name,
                        name_span,
                        type_params,
                        value,
                    },
                    span: start..end,
                }
            }
            _ => self.parse_assign_or_expr_stmt(),
        }
    }

    fn looks_like_type_alias(&self) -> bool {
        if !matches!(self.peek_at(1), TokenKind::Ident(_)) {
            return false;
        }
        match self.peek_at(2) {
            TokenKind::Assign => true,
            TokenKind::LBracket => {
                let mut i = self.pos + 3;
                let mut depth = 1usize;
                while i < self.tokens.len() && depth > 0 {
                    match self.tokens[i].kind {
                        TokenKind::LBracket => depth += 1,
                        TokenKind::RBracket => depth -= 1,
                        TokenKind::Newline | TokenKind::Eof => return false,
                        _ => {}
                    }
                    i += 1;
                }
                matches!(self.tokens.get(i).map(|t| &t.kind), Some(TokenKind::Assign))
            }
            _ => false,
        }
    }

    fn parse_import(&mut self) -> Stmt {
        let start = self.cur_span().start;
        self.advance(); // `import`
        let mut names = Vec::new();
        loop {
            let a_start = self.cur_span().start;
            let mut mod_name = self.expect_ident("module name").0;
            while self.eat(&TokenKind::Dot) {
                mod_name.push('.');
                mod_name.push_str(&self.expect_ident("submodule name").0);
            }
            let asname = if self.eat(&TokenKind::As) {
                Some(self.expect_ident("import alias").0)
            } else {
                None
            };
            let a_end = self.prev_span().end.max(a_start);
            names.push(Alias {
                name: mod_name,
                asname,
                span: a_start..a_end,
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let end = self.prev_span().end.max(start);
        Stmt {
            kind: StmtKind::Import(names),
            span: start..end,
        }
    }

    fn parse_import_from(&mut self) -> Stmt {
        let start = self.cur_span().start;
        self.advance(); // `from`
        let mut level = 0usize;
        loop {
            if self.eat(&TokenKind::Dot) {
                level += 1;
            } else if self.eat(&TokenKind::Ellipsis) {
                level += 3;
            } else {
                break;
            }
        }
        let module = if matches!(self.peek(), TokenKind::Ident(_)) {
            let mut mod_name = self.expect_ident("module name").0;
            while self.eat(&TokenKind::Dot) {
                mod_name.push('.');
                mod_name.push_str(&self.expect_ident("submodule name").0);
            }
            Some(mod_name)
        } else {
            None
        };
        self.expect(&TokenKind::Import, "`import`");
        let mut names = Vec::new();
        if self.eat(&TokenKind::Star) {
            names.push(Alias {
                name: "*".to_owned(),
                asname: None,
                span: self.prev_span(),
            });
        } else {
            let paren = self.eat(&TokenKind::LParen);
            loop {
                if paren && matches!(self.peek(), TokenKind::RParen | TokenKind::Eof) {
                    break;
                }
                let a_start = self.cur_span().start;
                let (sym, _) = self.expect_ident("imported symbol name");
                let asname = if self.eat(&TokenKind::As) {
                    Some(self.expect_ident("import alias").0)
                } else {
                    None
                };
                let a_end = self.prev_span().end.max(a_start);
                if !sym.is_empty() {
                    names.push(Alias {
                        name: sym,
                        asname,
                        span: a_start..a_end,
                    });
                }
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                if !paren
                    && matches!(
                        self.peek(),
                        TokenKind::Newline | TokenKind::Semi | TokenKind::Eof
                    )
                {
                    break;
                }
            }
            if paren {
                self.expect(&TokenKind::RParen, "`)`");
            }
        }
        let end = self.prev_span().end.max(start);
        Stmt {
            kind: StmtKind::ImportFrom {
                level,
                module,
                names,
            },
            span: start..end,
        }
    }
}

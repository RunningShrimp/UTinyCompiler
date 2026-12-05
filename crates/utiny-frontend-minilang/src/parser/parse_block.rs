use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_block(&mut self) -> BlockAst {
        if self.depth >= MAX_PARSE_DEPTH {
            let sp = self.peek().span.clone();
            self.emit_syntax(
                sp.clone(),
                "maximum block nesting depth exceeded",
                "simplify deeply nested blocks",
                format!("fn:{}:max_depth", self.current_fn),
                None,
            );
            self.pos = self.tokens.len().saturating_sub(1);
            return BlockAst {
                stmts: Vec::new(),
                span: sp,
            };
        }
        self.depth += 1;
        let start = self.bump().span.start; // `{`
        let mut stmts = Vec::new();
        while !self.at_eof() && self.peek().kind != TokenKind::RBrace {
            let before = self.pos;
            if let Some(stmt) = self.parse_stmt() {
                stmts.push(stmt);
            }
            if self.pos == before && !self.at_eof() && self.peek().kind != TokenKind::RBrace {
                self.bump();
                if !self.bump_recovery() {
                    break;
                }
            }
        }
        let end = if let Some(rb) = self.eat(&TokenKind::RBrace) {
            rb.span.end
        } else {
            let sp = self.peek().span.clone();
            self.emit_syntax(
                sp,
                "unclosed block `{`",
                "insert closing `}`",
                format!("fn:{}:unclosed_block", self.current_fn),
                None,
            );
            self.prev_end()
        };
        self.depth -= 1;
        BlockAst {
            stmts,
            span: start..end,
        }
    }

    fn expect_semicolon(&mut self, stmt_idx: usize, context: &str) -> usize {
        if let Some(semi) = self.eat(&TokenKind::Semi) {
            return semi.span.end;
        }
        let insert = self.prev_end();
        self.emit_syntax(
            insert..insert,
            format!("expected `;` after {context}"),
            "insert `;` at the end of the statement",
            format!("fn:{}/stmt:{stmt_idx}/semicolon", self.current_fn),
            Some("minilang.syntax.semicolon"),
        );
        // Only skip tokens if the next token does NOT clearly begin a valid statement or close block.
        if !matches!(
            self.peek().kind,
            TokenKind::RBrace
                | TokenKind::Let
                | TokenKind::If
                | TokenKind::While
                | TokenKind::Return
                | TokenKind::Ident(_)
                | TokenKind::Eof
        ) {
            self.sync_stmt();
        }
        insert
    }

    fn parse_stmt(&mut self) -> Option<Stmt> {
        self.stmt_counter += 1;
        let stmt_idx = self.stmt_counter;
        match self.peek().kind.clone() {
            TokenKind::Semi => {
                self.bump();
                None
            }
            TokenKind::Let => {
                self.bump();
                let (name, name_span) = match self.peek().kind.clone() {
                    TokenKind::Ident(n) => {
                        let tok = self.bump();
                        (n, tok.span)
                    }
                    _ => {
                        let sp = self.peek().span.clone();
                        self.emit_syntax(
                            sp,
                            "expected variable name after `let`",
                            "write `let name: Type = expr;`",
                            format!("fn:{}/stmt:{stmt_idx}/let_name", self.current_fn),
                            None,
                        );
                        self.sync_stmt();
                        return None;
                    }
                };
                let ty = if self.eat(&TokenKind::Colon).is_some() {
                    self.parse_type_ref(&format!("fn:{}/stmt:{stmt_idx}/let_type", self.current_fn))
                } else {
                    None
                };
                if self.eat(&TokenKind::Eq).is_none() {
                    let sp = self.peek().span.clone();
                    self.emit_syntax(
                        sp,
                        format!("expected `=` in `let {name}` binding"),
                        "initialize the variable with `= expr;`",
                        format!("fn:{}/stmt:{stmt_idx}/let_eq", self.current_fn),
                        None,
                    );
                    self.sync_stmt();
                    return None;
                }
                let init = self.parse_expr(true);
                self.expect_semicolon(stmt_idx, "let binding");
                Some(Stmt::Let {
                    name,
                    name_span,
                    ty,
                    init,
                })
            }
            TokenKind::If => Some(self.parse_if(stmt_idx)),
            TokenKind::While => {
                self.bump();
                let cond = self.parse_expr(false);
                let body = if self.peek().kind == TokenKind::LBrace {
                    self.parse_block()
                } else {
                    let sp = self.peek().span.clone();
                    self.emit_syntax(
                        sp.clone(),
                        "expected `{` after `while` condition",
                        "enclose the loop body in `{ ... }`",
                        format!("fn:{}/stmt:{stmt_idx}/while_body", self.current_fn),
                        None,
                    );
                    self.sync_stmt();
                    BlockAst {
                        stmts: Vec::new(),
                        span: sp,
                    }
                };
                Some(Stmt::While { cond, body })
            }
            TokenKind::Return => {
                self.bump();
                let value = self.parse_expr(true);
                self.expect_semicolon(stmt_idx, "return statement");
                Some(Stmt::Return { value })
            }
            TokenKind::Ident(target) if self.peek_next().kind == TokenKind::Eq => {
                let target_tok = self.bump();
                self.bump(); // `=`
                let value = self.parse_expr(true);
                self.expect_semicolon(stmt_idx, "assignment statement");
                Some(Stmt::Assign {
                    target,
                    target_span: target_tok.span,
                    value,
                })
            }
            _ => {
                let expr = self.parse_expr(true);
                if matches!(expr.kind, ExprKind::Error) {
                    self.sync_stmt();
                    return None;
                }
                self.expect_semicolon(stmt_idx, "expression statement");
                Some(Stmt::Expr { expr })
            }
        }
    }

    fn parse_if(&mut self, stmt_idx: usize) -> Stmt {
        let start = self.bump().span.start; // `if`
        let cond = self.parse_expr(false);
        let then_block = if self.peek().kind == TokenKind::LBrace {
            self.parse_block()
        } else {
            let sp = self.peek().span.clone();
            self.emit_syntax(
                sp.clone(),
                "expected `{` after `if` condition",
                "enclose the `if` branch in `{ ... }`",
                format!("fn:{}/stmt:{stmt_idx}/if_body", self.current_fn),
                None,
            );
            self.sync_stmt();
            BlockAst {
                stmts: Vec::new(),
                span: sp,
            }
        };
        let else_block = if self.eat(&TokenKind::Else).is_some() {
            if self.peek().kind == TokenKind::If {
                let nested_if = self.parse_if(stmt_idx);
                let nspan = match &nested_if {
                    Stmt::If { span, .. } => span.clone(),
                    _ => unreachable!(),
                };
                Some(BlockAst {
                    stmts: vec![nested_if],
                    span: nspan,
                })
            } else if self.peek().kind == TokenKind::LBrace {
                Some(self.parse_block())
            } else {
                let sp = self.peek().span.clone();
                self.emit_syntax(
                    sp.clone(),
                    "expected `{` or `if` after `else`",
                    "enclose the `else` branch in `{ ... }`",
                    format!("fn:{}/stmt:{stmt_idx}/else_body", self.current_fn),
                    None,
                );
                self.sync_stmt();
                Some(BlockAst {
                    stmts: Vec::new(),
                    span: sp,
                })
            }
        } else {
            None
        };
        let end = else_block
            .as_ref()
            .map(|b| b.span.end)
            .unwrap_or(then_block.span.end);
        Stmt::If {
            cond,
            then_block,
            else_block,
            span: start..end,
        }
    }

    pub(super) fn parse_expr(&mut self, allow_struct_lit: bool) -> Expr {
        if self.depth >= MAX_PARSE_DEPTH {
            let sp = self.peek().span.clone();
            self.emit_syntax(
                sp.clone(),
                "maximum expression nesting depth exceeded",
                "simplify deeply nested expressions",
                format!("fn:{}:max_expr_depth", self.current_fn),
                None,
            );
            self.pos = self.tokens.len().saturating_sub(1);
            return Expr {
                kind: ExprKind::Error,
                span: sp,
            };
        }
        self.depth += 1;
        let expr = self.parse_or(allow_struct_lit);
        self.depth -= 1;
        expr
    }
}

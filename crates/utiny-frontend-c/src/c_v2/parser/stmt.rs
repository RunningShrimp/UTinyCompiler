//! Statements, compound blocks, control flow, labels, and GNU inline assembly.

use crate::c_v2::{
    AsmOperand, AsmStmt, BlockItem, CAttr, CTokenKind, ForInit, Keyword, Punct, Stmt,
};

use super::Parser;

impl<'a> Parser<'a> {
    // ========================================================================
    // Statements
    // ========================================================================

    pub(super) fn parse_compound_stmt(&mut self) -> Stmt {
        self.typedef_scopes.push();
        let stmt = self.parse_compound_stmt_inner();
        let _ = self.typedef_scopes.pop();
        stmt
    }

    pub(super) fn parse_compound_stmt_inner(&mut self) -> Stmt {
        let start = self.cur_span();
        if !self.enter_depth() {
            self.sync_stmt();
            return Stmt::Error(start);
        }
        let _ = self.expect_punct(Punct::LBrace, "{");
        let items = self.parse_block_items();
        let _ = self.expect_punct(Punct::RBrace, "}");
        self.leave_depth();
        let end = self.prev_span();
        Stmt::Compound(items, self.merge_span(&start, &end))
    }

    pub(super) fn parse_block_items(&mut self) -> Vec<BlockItem> {
        let mut items = Vec::new();
        while self.at_kw(Keyword::GnuLabel) {
            let start = self.cur_span();
            let _ = self.ts.bump();
            let mut names = Vec::new();
            loop {
                if let Some(CTokenKind::Ident(name)) = self.peek_kind().cloned() {
                    let _ = self.ts.bump();
                    names.push(name.as_ref().to_owned());
                } else {
                    let sp = self.cur_span();
                    let found = self.describe_cur();
                    self.error(
                        "E-C-PARSE-01",
                        format!("expected label identifier after `__label__`, found `{found}`"),
                        sp,
                    );
                    break;
                }
                if self.eat_punct(Punct::Comma).is_none() {
                    break;
                }
            }
            let _ = self.expect_punct(Punct::Semi, ";");
            let end = self.prev_span();
            if !names.is_empty() {
                items.push(BlockItem::LocalLabels(names, self.merge_span(&start, &end)));
            }
        }
        while !self.at_punct(Punct::RBrace) && !self.is_eof() {
            let before = self.ts.pos();
            while self.eat_kw(Keyword::Extension).is_some() {}
            if self.at_kw(Keyword::StaticAssert) {
                if let Some(sa) = self.parse_static_assert() {
                    items.push(BlockItem::StaticAssert(sa));
                }
            } else {
                let leading_attrs = self.parse_attrs();
                if self.at_kw(Keyword::StaticAssert) {
                    if let Some(sa) = self.parse_static_assert() {
                        items.push(BlockItem::StaticAssert(sa));
                    }
                } else if self.starts_decl_spec() && !self.is_label_stmt() {
                    if let Some(decl) = self.parse_declaration_with_attrs(leading_attrs) {
                        items.push(BlockItem::Decl(decl));
                    }
                } else {
                    let stmt = self.parse_stmt_with_attrs(leading_attrs);
                    items.push(BlockItem::Stmt(stmt));
                }
            }
            if self.ts.pos() == before {
                self.sync_stmt();
            }
        }
        items
    }

    fn is_label_stmt(&self) -> bool {
        matches!(self.peek_kind(), Some(CTokenKind::Ident(_))) && self.at_punct_n(1, Punct::Colon)
    }

    fn parse_labeled_item(&mut self) -> Stmt {
        let attrs = self.parse_attrs();
        if self.at_punct(Punct::RBrace) {
            return Stmt::Expr(None, self.cur_span());
        }
        if self.starts_decl_spec() && !self.is_label_stmt() {
            let sp = self.cur_span();
            if let Some(decl) = self.parse_declaration_with_attrs(attrs) {
                return Stmt::Decl(decl);
            }
            return Stmt::Error(sp);
        }
        self.parse_stmt_with_attrs(attrs)
    }

    fn parse_stmt(&mut self) -> Stmt {
        let attrs = self.parse_attrs();
        self.parse_stmt_with_attrs(attrs)
    }

    fn parse_stmt_with_attrs(&mut self, leading_attrs: Vec<CAttr>) -> Stmt {
        if !self.enter_depth() {
            let sp = self.cur_span();
            self.sync_stmt();
            return Stmt::Error(sp);
        }
        let stmt = self.parse_stmt_inner(leading_attrs);
        self.leave_depth();
        stmt
    }

    fn parse_stmt_inner(&mut self, _leading_attrs: Vec<CAttr>) -> Stmt {
        let start = self.cur_span();
        if self.at_punct(Punct::LBrace) {
            return self.parse_compound_stmt();
        }
        if self.eat_punct(Punct::Semi).is_some() {
            return Stmt::Expr(None, start);
        }
        if self.is_label_stmt() {
            let name = self
                .ts
                .bump()
                .map(|t| t.raw.as_ref().to_owned())
                .unwrap_or_default();
            let _ = self.ts.bump(); // :
            let attrs = self.parse_attrs();
            let inner = if self.at_punct(Punct::RBrace) {
                Stmt::Expr(None, self.cur_span())
            } else if self.starts_decl_spec() && !self.is_label_stmt() {
                let sp = self.cur_span();
                if let Some(decl) = self.parse_declaration_with_attrs(Vec::new()) {
                    Stmt::Decl(decl)
                } else {
                    Stmt::Error(sp)
                }
            } else {
                self.parse_stmt()
            };
            let end = self.prev_span();
            return Stmt::Label(name, attrs, Box::new(inner), self.merge_span(&start, &end));
        }
        if self.eat_kw(Keyword::If).is_some() {
            let _ = self.expect_punct(Punct::LParen, "(");
            let cond = self.parse_expr();
            let _ = self.expect_punct(Punct::RParen, ")");
            let then_branch = Box::new(self.parse_stmt());
            let else_branch = if self.eat_kw(Keyword::Else).is_some() {
                Some(Box::new(self.parse_stmt()))
            } else {
                None
            };
            let end = self.prev_span();
            return Stmt::If {
                cond,
                then_branch,
                else_branch,
                span: self.merge_span(&start, &end),
            };
        }
        if self.eat_kw(Keyword::Switch).is_some() {
            let _ = self.expect_punct(Punct::LParen, "(");
            let cond = self.parse_expr();
            let _ = self.expect_punct(Punct::RParen, ")");
            let body = Box::new(self.parse_stmt());
            let end = self.prev_span();
            return Stmt::Switch {
                cond,
                body,
                span: self.merge_span(&start, &end),
            };
        }
        if self.eat_kw(Keyword::Case).is_some() {
            let low = self.parse_expr_no_comma();
            let high = if self.eat_punct(Punct::Ellipsis).is_some() {
                Some(self.parse_expr_no_comma())
            } else {
                None
            };
            let _ = self.expect_punct(Punct::Colon, ":");
            let inner = Box::new(self.parse_labeled_item());
            let end = self.prev_span();
            return Stmt::Case {
                low,
                high,
                stmt: inner,
                span: self.merge_span(&start, &end),
            };
        }
        if self.eat_kw(Keyword::Default).is_some() {
            let _ = self.expect_punct(Punct::Colon, ":");
            let inner = Box::new(self.parse_labeled_item());
            let end = self.prev_span();
            return Stmt::Default(inner, self.merge_span(&start, &end));
        }
        if self.eat_kw(Keyword::While).is_some() {
            let _ = self.expect_punct(Punct::LParen, "(");
            let cond = self.parse_expr();
            let _ = self.expect_punct(Punct::RParen, ")");
            let body = Box::new(self.parse_stmt());
            let end = self.prev_span();
            return Stmt::While {
                cond,
                body,
                span: self.merge_span(&start, &end),
            };
        }
        if self.eat_kw(Keyword::Do).is_some() {
            let body = Box::new(self.parse_stmt());
            if self.eat_kw(Keyword::While).is_none() {
                let sp = self.cur_span();
                self.error("E-C-PARSE-04", "expected `while` in `do ... while`", sp);
            }
            let _ = self.expect_punct(Punct::LParen, "(");
            let cond = self.parse_expr();
            let _ = self.expect_punct(Punct::RParen, ")");
            let _ = self.expect_punct(Punct::Semi, ";");
            let end = self.prev_span();
            return Stmt::DoWhile {
                body,
                cond,
                span: self.merge_span(&start, &end),
            };
        }
        if self.eat_kw(Keyword::For).is_some() {
            self.typedef_scopes.push();
            let _ = self.expect_punct(Punct::LParen, "(");
            let init = if self.eat_punct(Punct::Semi).is_some() {
                None
            } else if self.starts_decl_spec() {
                self.parse_declaration().map(|d| Box::new(ForInit::Decl(d)))
            } else {
                let e = self.parse_expr();
                let _ = self.expect_punct(Punct::Semi, ";");
                Some(Box::new(ForInit::Expr(e)))
            };
            let cond = if self.at_punct(Punct::Semi) {
                None
            } else {
                Some(self.parse_expr())
            };
            let _ = self.expect_punct(Punct::Semi, ";");
            let step = if self.at_punct(Punct::RParen) {
                None
            } else {
                Some(self.parse_expr())
            };
            let _ = self.expect_punct(Punct::RParen, ")");
            let body = Box::new(self.parse_stmt());
            let _ = self.typedef_scopes.pop();
            let end = self.prev_span();
            return Stmt::For {
                init,
                cond,
                step,
                body,
                span: self.merge_span(&start, &end),
            };
        }
        if self.eat_kw(Keyword::Goto).is_some() {
            if self.eat_punct(Punct::Star).is_some() {
                let e = self.parse_expr();
                let _ = self.expect_punct(Punct::Semi, ";");
                let end = self.prev_span();
                return Stmt::GotoExpr(e, self.merge_span(&start, &end));
            }
            let target = match self.peek_kind() {
                Some(CTokenKind::Ident(_)) => self
                    .ts
                    .bump()
                    .map(|t| t.raw.as_ref().to_owned())
                    .unwrap_or_default(),
                _ => {
                    let sp = self.cur_span();
                    self.error("E-C-PARSE-05", "expected label name after `goto`", sp);
                    String::new()
                }
            };
            let _ = self.expect_punct(Punct::Semi, ";");
            let end = self.prev_span();
            return Stmt::Goto(target, self.merge_span(&start, &end));
        }
        if self.eat_kw(Keyword::Continue).is_some() {
            let _ = self.expect_punct(Punct::Semi, ";");
            let end = self.prev_span();
            return Stmt::Continue(self.merge_span(&start, &end));
        }
        if self.eat_kw(Keyword::Break).is_some() {
            let _ = self.expect_punct(Punct::Semi, ";");
            let end = self.prev_span();
            return Stmt::Break(self.merge_span(&start, &end));
        }
        if self.eat_kw(Keyword::Return).is_some() {
            let expr = if self.at_punct(Punct::Semi) {
                None
            } else {
                Some(self.parse_expr())
            };
            let _ = self.expect_punct(Punct::Semi, ";");
            let end = self.prev_span();
            return Stmt::Return(expr, self.merge_span(&start, &end));
        }
        if self.at_kw(Keyword::Asm) {
            if let Some(asm) = self.parse_asm_stmt(false) {
                return Stmt::Asm(asm);
            }
            return Stmt::Error(start);
        }

        let expr = self.parse_expr();
        let _ = self.expect_punct(Punct::Semi, ";");
        let end = self.prev_span();
        Stmt::Expr(Some(expr), self.merge_span(&start, &end))
    }

    // ========================================================================
    // GNU asm / asm goto
    // ========================================================================

    pub(super) fn parse_asm_stmt(&mut self, file_scope: bool) -> Option<AsmStmt> {
        let start = self.cur_span();
        let _ = self.ts.bump(); // asm
        let mut is_volatile = false;
        let mut is_inline = false;
        let mut is_goto = false;
        if !file_scope {
            loop {
                match self.peek_kind() {
                    Some(CTokenKind::Kw(Keyword::Volatile)) => {
                        let _ = self.ts.bump();
                        is_volatile = true;
                    }
                    Some(CTokenKind::Kw(Keyword::Inline)) => {
                        let _ = self.ts.bump();
                        is_inline = true;
                    }
                    Some(CTokenKind::Kw(Keyword::Goto)) => {
                        let _ = self.ts.bump();
                        is_goto = true;
                    }
                    _ => break,
                }
            }
        }
        let _ = self.expect_punct(Punct::LParen, "(");
        let template = self
            .parse_concat_string_lit()
            .map(|s| String::from_utf8_lossy(&s.bytes).into_owned())
            .unwrap_or_default();

        let mut outputs = Vec::new();
        let mut inputs = Vec::new();
        let mut clobbers = Vec::new();
        let mut goto_labels = Vec::new();

        if !file_scope {
            let mut pending_colons = 0u8;
            if self.eat_asm_colon(&mut pending_colons) {
                outputs = self.parse_asm_operands(pending_colons);
            }
            if self.eat_asm_colon(&mut pending_colons) {
                inputs = self.parse_asm_operands(pending_colons);
            }
            if self.eat_asm_colon(&mut pending_colons) {
                while !self.at_asm_colon(pending_colons)
                    && !self.at_punct(Punct::RParen)
                    && !self.is_eof()
                {
                    if let Some(s) = self.parse_concat_string_lit() {
                        clobbers.push(String::from_utf8_lossy(&s.bytes).into_owned());
                    }
                    if self.eat_punct(Punct::Comma).is_none() {
                        break;
                    }
                }
            }
            if is_goto && self.eat_asm_colon(&mut pending_colons) {
                while let Some(CTokenKind::Ident(_)) = self.peek_kind() {
                    let lbl = self
                        .ts
                        .bump()
                        .map(|t| t.raw.as_ref().to_owned())
                        .unwrap_or_default();
                    goto_labels.push(lbl);
                    if self.eat_punct(Punct::Comma).is_none() {
                        break;
                    }
                }
            }
        }

        let _ = self.expect_punct(Punct::RParen, ")");
        let _ = self.expect_punct(Punct::Semi, ";");
        let end = self.prev_span();
        Some(AsmStmt {
            is_volatile,
            is_inline,
            is_goto,
            template,
            outputs,
            inputs,
            clobbers,
            goto_labels,
            span: self.merge_span(&start, &end),
        })
    }

    fn at_asm_colon(&self, pending: u8) -> bool {
        pending > 0 || self.at_punct(Punct::Colon) || self.at_punct(Punct::ColonColon)
    }

    fn eat_asm_colon(&mut self, pending: &mut u8) -> bool {
        if *pending > 0 {
            *pending -= 1;
            return true;
        }
        if self.eat_punct(Punct::Colon).is_some() {
            return true;
        }
        if self.eat_punct(Punct::ColonColon).is_some() {
            *pending += 1;
            return true;
        }
        false
    }

    fn parse_asm_operands(&mut self, pending_colons: u8) -> Vec<AsmOperand> {
        let mut ops = Vec::new();
        if self.at_asm_colon(pending_colons) || self.at_punct(Punct::RParen) {
            return ops;
        }
        while !self.is_eof() {
            let o_start = self.cur_span();
            let name = if self.eat_punct(Punct::LBracket).is_some() {
                let n = self.ts.bump().map(|t| t.raw.as_ref().to_owned());
                let _ = self.expect_punct(Punct::RBracket, "]");
                n
            } else {
                None
            };
            let constraint = self
                .parse_concat_string_lit()
                .map(|s| String::from_utf8_lossy(&s.bytes).into_owned())
                .unwrap_or_default();
            let _ = self.expect_punct(Punct::LParen, "(");
            let expr = self.parse_expr();
            let _ = self.expect_punct(Punct::RParen, ")");
            let o_end = self.prev_span();
            ops.push(AsmOperand {
                name,
                constraint,
                expr,
                span: self.merge_span(&o_start, &o_end),
            });
            if self.eat_punct(Punct::Comma).is_none() {
                break;
            }
        }
        ops
    }
}

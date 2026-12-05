use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_stmt_inner(&mut self) -> Result<Stmt, ()> {
        let start = self.cur_span().start;

        if matches!(
            self.peek(),
            Some(Token {
                kind: TokenKind::FallthroughComment,
                ..
            })
        ) {
            let sp = self.cur_span();
            self.pos += 1;
            return Ok(Stmt::Fallthrough(sp));
        }

        let (attr_maybe_unused, attr_fallthrough) = self.parse_attributes();
        if attr_fallthrough {
            self.consume_sym(";");
            let end = self.prev_span().end;
            return Ok(Stmt::Fallthrough(start..end));
        }

        if self.consume_sym(";") {
            return Ok(Stmt::Empty(start..self.prev_span().end));
        }

        if self.peek_sym("{") {
            let (stmts, end) = self.parse_block_stmts()?;
            return Ok(Stmt::Block(stmts, start..end));
        }

        // Unsupported C++20 coroutine / asm keywords
        if self.peek_kw("asm") {
            let sp = self.cur_span();
            self.pos += 1;
            self.skip_balanced_parens_or_until_semi();
            return Ok(Stmt::Unsupported {
                feature: "inline_asm".to_owned(),
                msg: "inline assembly (`asm`) is outside deterministic VM scope".to_owned(),
                span: sp,
            });
        }
        if self.peek_kw("co_await") || self.peek_kw("co_return") || self.peek_kw("co_yield") {
            let sp = self.cur_span();
            self.pos += 1;
            while !self.at_end() && !self.consume_sym(";") && !self.peek_sym("}") {
                self.pos += 1;
            }
            return Ok(Stmt::Unsupported {
                feature: "cpp20_coroutines".to_owned(),
                msg: "C++20 coroutines (`co_await`/`co_yield`/`co_return`) are outside deterministic VM scope".to_owned(),
                span: sp,
            });
        }

        if self.consume_kw("return") {
            let expr = if self.peek_sym(";") {
                None
            } else {
                Some(self.parse_expr()?)
            };
            let end = self.expect_sym(";")?.end;
            return Ok(Stmt::Return(expr, start..end));
        }

        if self.consume_kw("break") {
            let end = self.expect_sym(";")?.end;
            return Ok(Stmt::Break(start..end));
        }

        if self.consume_kw("continue") {
            let end = self.expect_sym(";")?.end;
            return Ok(Stmt::Continue(start..end));
        }

        if self.consume_kw("throw") {
            let expr = if self.peek_sym(";") {
                None
            } else {
                Some(self.parse_expr()?)
            };
            let end = self.expect_sym(";")?.end;
            return Ok(Stmt::Throw(expr, start..end));
        }

        if self.consume_kw("if") {
            let is_constexpr = self.consume_kw("constexpr");
            self.expect_sym("(")?;
            // Optional C++17 init-statement: `if (int x = f(); x > 0)`
            let mut init = None;
            let cond = if self.has_top_level_semi_before_rparen() {
                let s = self.parse_stmt()?;
                init = Some(Box::new(s));
                self.parse_expr()?
            } else {
                self.parse_expr()?
            };
            self.expect_sym(")")?;
            let then_branch = Box::new(self.parse_stmt()?);
            let else_branch = if self.consume_kw("else") {
                Some(Box::new(self.parse_stmt()?))
            } else {
                None
            };
            let end = self.prev_span().end;
            return Ok(Stmt::If {
                is_constexpr,
                init,
                cond,
                then_branch,
                else_branch,
                span: start..end,
            });
        }

        if self.consume_kw("while") {
            self.expect_sym("(")?;
            let cond = self.parse_expr()?;
            self.expect_sym(")")?;
            let body = Box::new(self.parse_stmt()?);
            let end = self.prev_span().end;
            return Ok(Stmt::While {
                cond,
                body,
                span: start..end,
            });
        }

        if self.consume_kw("do") {
            let body = Box::new(self.parse_stmt()?);
            if !self.consume_kw("while") {
                self.err_here("expected `while` after `do` body");
                return Err(());
            }
            self.expect_sym("(")?;
            let cond = self.parse_expr()?;
            self.expect_sym(")")?;
            let end = self.expect_sym(";")?.end;
            return Ok(Stmt::DoWhile {
                body,
                cond,
                span: start..end,
            });
        }

        if self.consume_kw("for") {
            return self.parse_for_stmt(start);
        }

        if self.consume_kw("switch") {
            return self.parse_switch_stmt(start);
        }

        if self.consume_kw("try") {
            return self.parse_try_stmt(start);
        }

        if self.consume_kw("static_assert") {
            self.expect_sym("(")?;
            let cond = self.parse_expr_no_comma()?;
            let msg = if self.consume_sym(",") {
                if let Some(Token {
                    kind: TokenKind::StrLit(b),
                    ..
                }) = self.peek().cloned()
                {
                    self.pos += 1;
                    Some(String::from_utf8_lossy(&b).into_owned())
                } else {
                    None
                }
            } else {
                None
            };
            self.expect_sym(")")?;
            let end = self.expect_sym(";")?.end;
            return Ok(Stmt::StaticAssert {
                cond,
                msg,
                span: start..end,
            });
        }

        if self.peek_kw("using")
            || self.peek_kw("typedef")
            || self.peek_kw("enum")
            || ((self.peek_kw("class") || self.peek_kw("struct") || self.peek_kw("union")) && {
                let save = self.pos;
                let ok = self.looks_like_class_decl();
                self.pos = save;
                ok
            })
        {
            if let Some(item) = self.parse_item()? {
                return Ok(Stmt::LocalItem(Box::new(item)));
            }
            return Ok(Stmt::Empty(start..self.prev_span().end));
        }

        // Speculatively try structured binding or local variable declaration!
        let save = self.pos;
        let save_bag_len = self.bag.len();
        if let Some(stmt) = self.try_parse_local_decl(start, attr_maybe_unused) {
            if self.bag.len() == save_bag_len {
                return Ok(stmt);
            }
        }
        self.pos = save;

        // Expression statement
        let expr = self.parse_expr()?;
        let end = self.expect_sym(";")?.end;
        Ok(Stmt::Expr(expr, start..end))
    }

    fn has_top_level_semi_before_rparen(&self) -> bool {
        let mut i = self.pos;
        let mut depth = 0_usize;
        while i < self.tokens.len() {
            match &self.tokens[i].kind {
                TokenKind::Sym("(") | TokenKind::Sym("[") | TokenKind::Sym("{") => depth += 1,
                TokenKind::Sym(")") if depth == 0 => return false,
                TokenKind::Sym(")") | TokenKind::Sym("]") | TokenKind::Sym("}") => {
                    depth = depth.saturating_sub(1);
                }
                TokenKind::Sym(";") if depth == 0 => return true,
                _ => {}
            }
            i += 1;
        }
        false
    }

    pub(super) fn has_range_for_colon(&self) -> bool {
        let mut i = self.pos;
        let mut depth = 0_usize;
        while i < self.tokens.len() {
            match &self.tokens[i].kind {
                TokenKind::Sym("(") | TokenKind::Sym("[") | TokenKind::Sym("{") => depth += 1,
                TokenKind::Sym(")") if depth == 0 => return false,
                TokenKind::Sym(")") | TokenKind::Sym("]") | TokenKind::Sym("}") => {
                    depth = depth.saturating_sub(1);
                }
                TokenKind::Sym(";") if depth == 0 => return false,
                TokenKind::Sym(":") if depth == 0 => return true,
                _ => {}
            }
            i += 1;
        }
        false
    }
}

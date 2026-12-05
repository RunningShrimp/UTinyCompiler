use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_for_stmt(&mut self, start: usize) -> Result<Stmt, ()> {
        self.expect_sym("(")?;
        if self.has_range_for_colon() {
            let dstart = self.cur_span().start;
            let ty = self.parse_type_expr()?;
            let (names, is_structured) = if self.consume_sym("[") {
                let mut ns = Vec::new();
                while !self.at_end() && !self.peek_sym("]") {
                    ns.push(self.expect_ident()?);
                    if !self.consume_sym(",") {
                        break;
                    }
                }
                self.expect_sym("]")?;
                (ns, true)
            } else {
                (vec![self.expect_ident()?], false)
            };
            let dend = self.prev_span().end;
            self.expect_sym(":")?;
            let range = self.parse_expr()?;
            self.expect_sym(")")?;
            let body = Box::new(self.parse_stmt()?);
            let end = self.prev_span().end;
            return Ok(Stmt::RangeFor {
                decl: RangeForDecl {
                    ty,
                    names,
                    is_structured,
                    span: dstart..dend,
                },
                range,
                body,
                span: start..end,
            });
        }

        let init = if self.consume_sym(";") {
            None
        } else {
            Some(Box::new(self.parse_stmt()?))
        };
        let cond = if self.peek_sym(";") {
            None
        } else {
            Some(self.parse_expr()?)
        };
        self.expect_sym(";")?;
        let step = if self.peek_sym(")") {
            None
        } else {
            Some(self.parse_expr()?)
        };
        self.expect_sym(")")?;
        let body = Box::new(self.parse_stmt()?);
        let end = self.prev_span().end;
        Ok(Stmt::For {
            init,
            cond,
            step,
            body,
            span: start..end,
        })
    }

    pub(super) fn parse_switch_stmt(&mut self, start: usize) -> Result<Stmt, ()> {
        self.expect_sym("(")?;
        let cond = self.parse_expr()?;
        self.expect_sym(")")?;
        self.expect_sym("{")?;
        let mut cases = Vec::new();
        while !self.at_end() && !self.peek_sym("}") {
            let cstart = self.cur_span().start;
            let label = if self.consume_kw("case") {
                let e = self.parse_expr()?;
                self.expect_sym(":")?;
                Some(e)
            } else if self.consume_kw("default") {
                self.expect_sym(":")?;
                None
            } else {
                self.err_here("expected `case` or `default` inside `switch`");
                let prev = self.pos;
                if !self.sync_to_stmt_or_item(prev) {
                    break;
                }
                continue;
            };
            let mut stmts = Vec::new();
            let mut has_fallthrough = false;
            while !self.at_end()
                && !self.peek_sym("}")
                && !self.peek_kw("case")
                && !self.peek_kw("default")
            {
                let prev = self.pos;
                match self.parse_stmt() {
                    Ok(Stmt::Fallthrough(_)) => {
                        has_fallthrough = true;
                    }
                    Ok(s) => stmts.push(s),
                    Err(()) => {
                        if !self.sync_to_stmt_or_item(prev) {
                            break;
                        }
                    }
                }
            }
            let cend = self.prev_span().end;
            cases.push(SwitchCase {
                label,
                stmts,
                has_fallthrough,
                span: cstart..cend,
            });
        }
        let end = self.expect_sym("}")?.end;
        Ok(Stmt::Switch {
            cond,
            cases,
            span: start..end,
        })
    }

    pub(super) fn parse_try_stmt(&mut self, start: usize) -> Result<Stmt, ()> {
        let (try_body, _) = self.parse_block_stmts()?;
        let mut catches = Vec::new();
        while self.consume_kw("catch") {
            let cstart = self.cur_span().start;
            self.expect_sym("(")?;
            let param = if self.consume_sym("...") {
                None
            } else {
                let ty = self.parse_type_expr()?;
                let nm = self.consume_any_ident().map(|(n, _)| n);
                Some((ty, nm))
            };
            self.expect_sym(")")?;
            let (body, cend) = self.parse_block_stmts()?;
            catches.push(CatchClause {
                param,
                body,
                span: cstart..cend,
            });
        }
        if catches.is_empty() {
            self.err_here("expected at least one `catch` clause after `try`");
            return Err(());
        }
        let end = self.prev_span().end;
        Ok(Stmt::Try {
            try_body,
            catches,
            span: start..end,
        })
    }
}

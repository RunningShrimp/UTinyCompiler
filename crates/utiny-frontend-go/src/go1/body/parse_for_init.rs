use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_for_init(&mut self) -> Go1Result<(bool, Option<&'a Token<'a>>)> {
        if self.cursor.consume(";") {
            return Ok((true, None));
        }
        let slice = self.cursor.tokens.as_slice();
        if matches!(slice, [name, op, ..] if is_identifier(name.text) && matches!(op.text, "=" | ":=" | "+=" | "-=" | "*=" | "/=" | ","))
        {
            let init_tok = if slice[1].text == ":=" {
                Some(&slice[0])
            } else {
                None
            };
            self.parse_named_statement()?;
            self.cursor.expect(";")?;
            return Ok((true, init_tok));
        }
        Ok((false, None))
    }

    pub(super) fn parse_loop_control(&mut self) -> Go1Result<()> {
        let tok = self.cursor.tokens.next().expect("loop control");
        let target_label = if self
            .cursor
            .peek()
            .is_some_and(|t| is_identifier(t.text) && !matches!(t.text, "case" | "default"))
        {
            Some(self.cursor.expect_identifier()?.text.to_owned())
        } else {
            None
        };
        // Go 1.23 range-over-func yield closure: `break` returns false, `continue` returns true
        if self.in_yield_range && self.loops.is_empty() && target_label.is_none() {
            self.emit(InstructionV2::ConstBool(tok.text == "continue"));
            self.end_block(TerminatorV2::Return { count: 1 });
            return Ok(());
        }
        let ctx = if let Some(ref lbl) = target_label {
            self.loops
                .iter_mut()
                .rev()
                .find(|c| c.label.as_deref() == Some(lbl.as_str()))
                .ok_or_else(|| {
                    go1_error(
                        self.cursor.file,
                        tok.span.clone(),
                        "E-GO1-LOOP-CONTROL",
                        "bind",
                        format!("unknown loop label {lbl:?}"),
                    )
                })?
        } else {
            self.loops.last_mut().ok_or_else(|| {
                go1_error(
                    self.cursor.file,
                    tok.span.clone(),
                    "E-GO1-LOOP-CONTROL",
                    "bind",
                    format!("{} requires an enclosing loop", tok.text),
                )
            })?
        };
        if tok.text == "break" {
            ctx.has_break = true;
            ctx.breaks.extend(self.current_block.take());
        } else {
            let target = ctx.continue_block;
            self.jump_to(target);
        }
        Ok(())
    }

    // ---- Expressions ----

    pub(super) fn parse_expr(&mut self, min_prec: u8) -> Go1Result<Expr> {
        if self.expr_depth >= MAX_PARSE_DEPTH {
            return Err(self
                .cursor
                .error("expression nesting exceeds maximum depth"));
        }
        self.expr_depth += 1;
        let res = self.parse_expr_inner(min_prec);
        self.expr_depth -= 1;
        res
    }

    fn parse_expr_inner(&mut self, min_prec: u8) -> Go1Result<Expr> {
        let mut left = self.parse_operand()?;
        while let Some((op, prec)) = self.cursor.peek().and_then(|t| binary_op(t.text)) {
            if prec < min_prec {
                break;
            }
            let op_tok = self.cursor.tokens.next().expect("op");
            let right = self.parse_expr(prec + 1)?;
            left = self.check_binary(op, op_tok.span.clone(), left, right)?;
        }
        Ok(left)
    }

    pub(super) fn parse_operand(&mut self) -> Go1Result<Expr> {
        let base = self.parse_primary()?;
        self.parse_postfix(base)
    }

    pub(super) fn parse_postfix(&mut self, mut expr: Expr) -> Go1Result<Expr> {
        while self
            .cursor
            .peek()
            .is_some_and(|t| matches!(t.text, "." | "(" | "["))
        {
            let before = self.cursor.tokens.len();
            expr = self.parse_postfix_step(expr)?;
            if self.cursor.tokens.len() == before {
                break;
            }
        }
        Ok(expr)
    }
}

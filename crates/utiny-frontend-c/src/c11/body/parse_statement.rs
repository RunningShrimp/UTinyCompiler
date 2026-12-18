use super::*;

mod case_range_fn;
mod control_flow;
mod expr_stmt;
mod if_stmt;
mod loops;
mod return_stmt;
mod switch;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Parses and lowers one statement, dispatching by leading keyword or
    /// label. Returns whether the statement terminates control flow.
    pub(super) fn parse_statement(&mut self) -> C11Result<bool> {
        self.last_stmt_had_fallthrough_attr = false;
        if self.peek_kw("_Static_assert") || self.peek_kw("static_assert") {
            parse_static_assert_decl(
                self.tokens,
                &mut self.index,
                self.file,
                self.source_len,
                self.env,
            )?;
            return Ok(false);
        }
        if matches!(
            (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
            (
                Some(Token { kind: TokenKind::Symbol(a), .. }),
                Some(Token { kind: TokenKind::Symbol(b), .. })
            ) if a == "[" && b == "["
        ) {
            let attrs =
                parse_c23_attributes(self.tokens, &mut self.index, self.file, self.source_len)?;
            if self.consume_sym(";") {
                self.last_stmt_had_fallthrough_attr = attrs.fallthrough;
                return Ok(false);
            }
            if is_type_specifier_start(self.peek(), self.env) {
                self.parse_local_decl_with_attrs(attrs)?;
                self.expect_sym(";")?;
                return Ok(false);
            }
        }
        if self.peek_sym("{") {
            return self.parse_block(true);
        }
        if self.consume_sym(";") {
            return Ok(false);
        }
        if self.peek_kw("asm")
            || self.peek_kw("__asm__")
            || self.peek_kw("__asm")
            || self.peek_kw("asm_inline")
        {
            return self.parse_asm_statement();
        }
        if self.consume_kw("goto") {
            return self.parse_goto_statement();
        }
        if self.is_label_statement() {
            return self.parse_labeled_statement();
        }
        if self.consume_kw("if") {
            return self.parse_if_statement();
        }
        if self.consume_kw("do") {
            return self.parse_do_while_statement();
        }
        if self.consume_kw("switch") {
            return self.parse_switch_statement();
        }
        if self.consume_kw("while") {
            return self.parse_while_statement();
        }
        if self.consume_kw("for") {
            return self.parse_for_statement();
        }
        if self.consume_kw("break") {
            return self.parse_break_statement();
        }
        if self.consume_kw("continue") {
            return self.parse_continue_statement();
        }
        if self.consume_kw("return") {
            return self.parse_return_statement();
        }
        self.parse_expression_statement()
    }
}

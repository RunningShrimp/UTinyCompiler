use super::*;

mod case_range_fn;
mod control_flow;
mod expr_stmt;
mod for_post_detour_fn;
mod if_stmt;
mod loop_termination_fn;
mod loops;
mod manual_scope_fn;
mod return_stmt;
mod static_assert_fn;
mod switch;
mod switch_flow;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Parses and lowers one statement, dispatching by leading keyword or
    /// label. Returns whether the statement terminates control flow.
    pub(super) fn parse_statement(&mut self) -> C11Result<bool> {
        self.last_stmt_had_fallthrough_attr = false;
        self.flow_restored_fallthrough = false;
        if self.peek_kw("_Static_assert") || self.peek_kw("static_assert") {
            self.parse_body_static_assert()?;
            return Ok(false);
        }
        if matches!(
            self.peek(),
            Some(Token {
                kind: TokenKind::Ident(name),
                ..
            }) if name == "__label__"
        ) {
            self.index += 1;
            loop {
                let (name, _) = self.expect_ident()?;
                self.declare_local_label(&name);
                if !self.consume_sym(",") {
                    break;
                }
            }
            self.expect_sym(";")?;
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
            if self.is_type_start_at(self.peek()) {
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
        if self.is_type_start_at(self.peek())
            || is_declaration_attribute_start(self.tokens, self.index)
        {
            self.parse_local_decl()?;
            self.expect_sym(";")?;
            return Ok(false);
        }
        self.parse_expression_statement()
    }

    /// Parses a non-braced control-flow body (`if (c) stmt;`, loop bodies,
    /// switch cases). Inside a GNU statement expression such a body is not
    /// the statement expression's root block, so its trailing expression
    /// statement must not keep its value on the operand stack across the
    /// branch block's Jump (r14 card 11: pr_warn_ratelimited/printk shape).
    pub(super) fn parse_substatement(&mut self) -> C11Result<bool> {
        let prev = self.stmt_expr_depth;
        if prev != usize::MAX {
            self.stmt_expr_depth += 1;
        }
        let res = self.parse_statement();
        self.stmt_expr_depth = prev;
        res
    }
}

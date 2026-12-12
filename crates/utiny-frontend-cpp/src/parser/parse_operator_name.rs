use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_operator_name(&mut self) -> Result<(FuncName, Span), ()> {
        let start = self.cur_span().start;
        self.consume_kw("operator");
        // Literal operator (UDL): `operator""` [suffix] — e.g. `operator""_a`.
        if matches!(self.peek(), Some(t) if matches!(t.kind, TokenKind::StrLit(_))) {
            self.pos += 1;
            let mut name = "operator\"\"".to_string();
            if let Some(Token {
                kind: TokenKind::Ident(sfx),
                ..
            }) = self.peek()
            {
                name.push_str(sfx);
                self.pos += 1;
            }
            let end = self.prev_span().end;
            return Ok((FuncName::Ident(name), start..end));
        }
        let kind = if self.consume_sym("+") {
            OpKind::Add
        } else if self.consume_sym("-") {
            OpKind::Sub
        } else if self.consume_sym("*") {
            OpKind::Mul
        } else if self.consume_sym("/") {
            OpKind::Div
        } else if self.consume_sym("%") {
            OpKind::Mod
        } else if self.consume_sym("==") {
            OpKind::Eq
        } else if self.consume_sym("!=") {
            OpKind::Ne
        } else if self.consume_sym("<=") {
            OpKind::Le
        } else if self.consume_sym(">=") {
            OpKind::Ge
        } else if self.consume_sym("<") {
            OpKind::Lt
        } else if self.consume_sym(">") {
            OpKind::Gt
        } else if self.consume_sym("[") {
            self.expect_sym("]")?;
            OpKind::Subscript
        } else if self.consume_sym("(") {
            self.expect_sym(")")?;
            OpKind::Call
        } else if self.consume_sym("->") {
            OpKind::Arrow
        } else if self.consume_sym("++") {
            OpKind::Inc
        } else if self.consume_sym("--") {
            OpKind::Dec
        } else if self.consume_sym("<<") {
            OpKind::Shl
        } else if self.consume_sym(">>") {
            OpKind::Shr
        } else if self.consume_sym("=") {
            OpKind::Assign
        } else if self.consume_sym("+=") {
            OpKind::AddAssign
        } else if self.consume_sym("-=") {
            OpKind::SubAssign
        } else if self.consume_sym("*=") {
            OpKind::MulAssign
        } else if self.consume_sym("/=") {
            OpKind::DivAssign
        } else if self.consume_sym("%=") {
            OpKind::ModAssign
        } else if self.consume_sym("<<=") {
            OpKind::ShlAssign
        } else if self.consume_sym(">>=") {
            OpKind::ShrAssign
        } else if self.consume_sym("&=") {
            OpKind::BitAndAssign
        } else if self.consume_sym("|=") {
            OpKind::BitOrAssign
        } else if self.consume_sym("^=") {
            OpKind::BitXorAssign
        } else if self.consume_sym("&") {
            OpKind::BitAnd
        } else if self.consume_sym("|") {
            OpKind::BitOr
        } else if self.consume_sym("^") {
            OpKind::BitXor
        } else if self.consume_sym("~") {
            OpKind::BitNot
        } else if self.consume_sym("!") {
            OpKind::LogNot
        } else if self.consume_sym("&&") {
            OpKind::LogAnd
        } else if self.consume_sym("||") {
            OpKind::LogOr
        } else {
            let target = self.parse_type_expr()?;
            let end = self.prev_span().end;
            return Ok((FuncName::Conversion(target), start..end));
        };
        let end = self.prev_span().end;
        Ok((FuncName::Operator(kind), start..end))
    }
}

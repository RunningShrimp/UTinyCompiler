use super::*;

mod predefined_func_name_fn;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn parse_postfix(&mut self) -> C11Result<Expr> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.consume_sym(".") {
                let (field, fspan) = self.expect_ident()?;
                let span = expr.span().start..fspan.end;
                expr = Expr::Field(Box::new(expr), field, span);
            } else if self.consume_sym("->") {
                let (field, fspan) = self.expect_ident()?;
                let span = expr.span().start..fspan.end;
                expr = Expr::Arrow(Box::new(expr), field, span);
            } else if self.consume_sym("[") {
                let idx = self.parse_expr()?;
                let end = self.expect_sym("]")?.end;
                let span = expr.span().start..end;
                expr = Expr::Index(Box::new(expr), Box::new(idx), span);
            } else if self.consume_sym("(") {
                let mut args = Vec::new();
                if !self.consume_sym(")") {
                    loop {
                        args.push(self.parse_expr_no_comma()?);
                        if self.consume_sym(")") {
                            break;
                        }
                        self.expect_sym(",")?;
                    }
                }
                let end = self.tokens[self.index - 1].span.end;
                let span = expr.span().start..end;
                expr = Expr::Call(Box::new(expr), args, span);
            } else if self.consume_sym("++") {
                let end = self.tokens[self.index - 1].span.end;
                let span = expr.span().start..end;
                expr = Expr::PostIncDec(Box::new(expr), true, span);
            } else if self.consume_sym("--") {
                let end = self.tokens[self.index - 1].span.end;
                let span = expr.span().start..end;
                expr = Expr::PostIncDec(Box::new(expr), false, span);
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> C11Result<Expr> {
        if self.expr_depth >= MAX_PARSE_DEPTH {
            return Err(c11_error(
                self.file,
                self.current_span(),
                "E-C11-SYNTAX",
                "parse",
                "expression nesting exceeds maximum depth",
            ));
        }
        let tok = self.peek().ok_or_else(|| {
            c11_error(
                self.file,
                self.current_span(),
                "E-C11-SYNTAX",
                "parse",
                "expected expression",
            )
        })?;
        let span = tok.span.clone();
        match &tok.kind {
            TokenKind::IntLit(text) => {
                let text = text.clone();
                self.index += 1;
                let (ty, bits) = parse_c11_int_literal(&text, self.file, span.clone())?;
                Ok(Expr::IntLit(ty, bits, span))
            }
            TokenKind::FloatLit(text) => {
                let text = text.clone();
                self.index += 1;
                let (ty, bits, imag) = parse_c11_float_literal(&text, self.file, span.clone())?;
                Ok(Expr::FloatLit(ty, bits, imag, span))
            }
            TokenKind::CharLit(val) => {
                let val = *val;
                self.index += 1;
                Ok(Expr::IntLit(C11Type::Int, (val as i64) as u64, span))
            }
            TokenKind::StringLit(bytes) => {
                let mut combined = bytes.clone();
                let mut end = span.end;
                self.index += 1;
                while let Some(Token {
                    kind: TokenKind::StringLit(more),
                    span: mspan,
                }) = self.tokens.get(self.index)
                {
                    combined.extend_from_slice(more);
                    end = mspan.end;
                    self.index += 1;
                }
                Ok(Expr::StringLit(combined, span.start..end))
            }
            TokenKind::WideStringLit(units) => {
                let mut combined = units.clone();
                let mut end = span.end;
                self.index += 1;
                while let Some(Token {
                    kind: TokenKind::WideStringLit(more),
                    span: mspan,
                }) = self.tokens.get(self.index)
                {
                    combined.extend_from_slice(more);
                    end = mspan.end;
                    self.index += 1;
                }
                Ok(Expr::WideStringLit(combined, span.start..end))
            }
            TokenKind::Keyword(k) if k == "true" => {
                self.index += 1;
                Ok(Expr::BoolLit(true, span))
            }
            TokenKind::Keyword(k) if k == "false" => {
                self.index += 1;
                Ok(Expr::BoolLit(false, span))
            }
            TokenKind::Keyword(k) if k == "nullptr" => {
                self.index += 1;
                Ok(Expr::Nullptr(span))
            }
            TokenKind::Keyword(k) if k == "_Generic" => {
                self.index += 1;
                self.expect_sym("(")?;
                let ctrl = self.parse_expr_no_comma()?;
                self.expect_sym(",")?;
                let mut assocs = Vec::new();
                loop {
                    let assoc_ty = if self.consume_kw("default") {
                        None
                    } else {
                        let (base, q) = parse_type_specifier_with_quals(
                            self.tokens,
                            &mut self.index,
                            self.file,
                            self.source_len,
                            self.env,
                        )?;
                        let (t, _) = parse_pointer_stars(
                            base,
                            q,
                            self.tokens,
                            &mut self.index,
                            self.file,
                            self.env,
                        )?;
                        Some(t)
                    };
                    self.expect_sym(":")?;
                    let aexpr = self.parse_expr_no_comma()?;
                    assocs.push((assoc_ty, aexpr));
                    if self.consume_sym(")") {
                        break;
                    }
                    self.expect_sym(",")?;
                }
                let end = self.tokens[self.index - 1].span.end;
                Ok(Expr::Generic {
                    ctrl: Box::new(ctrl),
                    assocs,
                    span: span.start..end,
                })
            }
            TokenKind::Ident(name) if name == "NULL" => {
                self.index += 1;
                Ok(Expr::Null(span))
            }
            // `__func__` (and the GNU `__FUNCTION__`) is the string literal
            // of the enclosing function's name (C11 6.4.2.2), so it decays,
            // sizes and initializes like one.
            TokenKind::Ident(name) if self.is_predefined_func_name(name) => {
                self.index += 1;
                Ok(Expr::StringLit(self.function.as_bytes().to_vec(), span))
            }
            TokenKind::Ident(name) => {
                let name = name.clone();
                self.index += 1;
                Ok(Expr::Var(name, span))
            }
            TokenKind::Symbol(s) if s == "(" => {
                self.index += 1;
                // GNU statement expression `({ stmt; value; })`: capture the
                // balanced `{ ... }` token range; statements lower in place
                // when the enclosing expression lowers this node.
                if matches!(
                    self.tokens.get(self.index),
                    Some(Token { kind: TokenKind::Symbol(b), .. }) if b == "{"
                ) {
                    let start = self.index;
                    let mut depth = 0usize;
                    let mut end = None;
                    while let Some(t) = self.tokens.get(self.index) {
                        if let TokenKind::Symbol(sym) = &t.kind {
                            match sym.as_str() {
                                "{" | "(" | "[" => depth += 1,
                                "}" | ")" | "]" => {
                                    depth -= 1;
                                    if depth == 0 && sym == "}" {
                                        self.index += 1;
                                        end = Some(self.index);
                                        break;
                                    }
                                }
                                _ => {}
                            }
                        }
                        self.index += 1;
                    }
                    let Some(end) = end else {
                        return Err(c11_error(
                            self.file,
                            span,
                            "E-C11-SYNTAX",
                            "parse",
                            "unterminated statement expression",
                        ));
                    };
                    self.expect_sym(")")?;
                    let span = span.start..self.tokens[self.index - 1].span.end;
                    return Ok(Expr::StatementExpression {
                        body: start..end,
                        span,
                    });
                }
                let e = self.parse_expr()?;
                self.expect_sym(")")?;
                Ok(e)
            }
            _ => Err(c11_error(
                self.file,
                span,
                "E-C11-SYNTAX",
                "parse",
                "expected expression",
            )),
        }
    }
}

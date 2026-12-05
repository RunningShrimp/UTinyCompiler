use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_primary(&mut self, allow_struct_lit: bool) -> Expr {
        match self.peek().kind.clone() {
            TokenKind::IntLit(v) => {
                let tok = self.bump();
                Expr {
                    kind: ExprKind::IntLit(v),
                    span: tok.span,
                }
            }
            TokenKind::FloatLit(v) => {
                let tok = self.bump();
                Expr {
                    kind: ExprKind::FloatLit(v),
                    span: tok.span,
                }
            }
            TokenKind::True => {
                let tok = self.bump();
                Expr {
                    kind: ExprKind::BoolLit(true),
                    span: tok.span,
                }
            }
            TokenKind::False => {
                let tok = self.bump();
                Expr {
                    kind: ExprKind::BoolLit(false),
                    span: tok.span,
                }
            }
            TokenKind::LParen => {
                let start = self.bump().span.start;
                let inner = self.parse_expr(true);
                let end = if let Some(rp) = self.eat(&TokenKind::RParen) {
                    rp.span.end
                } else {
                    let sp = self.peek().span.clone();
                    self.emit_syntax(
                        sp,
                        "expected closing `)`",
                        "close the parenthesized expression with `)`",
                        format!("fn:{}:rparen", self.current_fn),
                        None,
                    );
                    inner.span.end
                };
                Expr {
                    kind: inner.kind,
                    span: start..end,
                }
            }
            TokenKind::Ident(name) => {
                let tok = self.bump();
                let start = tok.span.start;

                // Explicit numeric conversion: `i32(expr)`, `i64(expr)`, `f64(expr)`
                if self.peek().kind == TokenKind::LParen {
                    if let Some(target) = match name.as_str() {
                        "i32" => Some(CastTarget::I32),
                        "i64" => Some(CastTarget::I64),
                        "f64" => Some(CastTarget::F64),
                        _ => None,
                    } {
                        self.bump(); // `(`
                        let inner = self.parse_expr(true);
                        let end = if let Some(rp) = self.eat(&TokenKind::RParen) {
                            rp.span.end
                        } else {
                            let sp = self.peek().span.clone();
                            self.emit_syntax(
                                sp,
                                format!("expected `)` after `{}()` conversion", target.as_str()),
                                "close the explicit conversion with `)`",
                                format!("fn:{}:cast_rparen", self.current_fn),
                                None,
                            );
                            inner.span.end
                        };
                        return Expr {
                            kind: ExprKind::Cast {
                                target,
                                expr: Box::new(inner),
                            },
                            span: start..end,
                        };
                    }
                    // Local function call: `callee(args...)`
                    return self.parse_call_args(None, name, tok.span, start);
                }

                // Cross-module qualified expression: `mod::name(...)` or `mod::Struct { ... }`
                if self.eat(&TokenKind::ColonColon).is_some() {
                    let (member, member_span) = match self.peek().kind.clone() {
                        TokenKind::Ident(m) => {
                            let mt = self.bump();
                            (m, mt.span)
                        }
                        _ => {
                            let sp = self.peek().span.clone();
                            self.emit_syntax(
                                sp.clone(),
                                format!("expected identifier after `{name}::`"),
                                "write `module::symbol(...)` or `module::Struct { ... }`",
                                format!("fn:{}:qual_ident", self.current_fn),
                                None,
                            );
                            return Expr {
                                kind: ExprKind::Error,
                                span: start..sp.end,
                            };
                        }
                    };
                    let full_name_span = start..member_span.end;
                    if self.peek().kind == TokenKind::LParen {
                        return self.parse_call_args(Some(name), member, full_name_span, start);
                    }
                    if allow_struct_lit && self.peek().kind == TokenKind::LBrace {
                        return self.parse_struct_lit(Some(name), member, full_name_span, start);
                    }
                    self.emit_syntax(
                        full_name_span.clone(),
                        format!(
                            "expected `(` for call or `{{` for struct literal after `{name}::{member}`"
                        ),
                        "invoke the imported function with `(...)` or construct the struct with `{ ... }`",
                        format!("fn:{}:qual_expr", self.current_fn),
                        None,
                    );
                    return Expr {
                        kind: ExprKind::Error,
                        span: full_name_span,
                    };
                }

                // Local struct literal: `Point { x: 1, y: 2 }`
                if allow_struct_lit && self.peek().kind == TokenKind::LBrace {
                    // Guard: check `{ }` or `{ ident : ... }` so malformed blocks don't confuse struct lits.
                    let looks_like_struct_lit = matches!(self.peek_next().kind, TokenKind::RBrace)
                        || (matches!(self.peek_next().kind, TokenKind::Ident(_))
                            && matches!(self.peek_at(2).kind, TokenKind::Colon));
                    if looks_like_struct_lit {
                        return self.parse_struct_lit(None, name, tok.span, start);
                    }
                }

                Expr {
                    kind: ExprKind::Ident(name),
                    span: tok.span,
                }
            }
            _ => {
                let sp = self.peek().span.clone();
                self.emit_syntax(
                    sp.clone(),
                    "expected expression",
                    "provide a valid expression",
                    format!("fn:{}/stmt:{}/expr", self.current_fn, self.stmt_counter),
                    None,
                );
                Expr {
                    kind: ExprKind::Error,
                    span: sp,
                }
            }
        }
    }

    fn parse_call_args(
        &mut self,
        module: Option<String>,
        callee: String,
        callee_span: Range<usize>,
        start: usize,
    ) -> Expr {
        self.bump(); // `(`
        let mut args = Vec::new();
        while !self.at_eof() && self.peek().kind != TokenKind::RParen {
            let before = self.pos;
            args.push(self.parse_expr(true));
            if self.eat(&TokenKind::Comma).is_none() && self.peek().kind != TokenKind::RParen {
                let sp = self.peek().span.clone();
                self.emit_syntax(
                    sp,
                    format!("expected `,` or `)` in call to `{callee}`"),
                    "separate call arguments with `,` and close with `)`",
                    format!("fn:{}:call:{callee}:sep", self.current_fn),
                    None,
                );
                if !self.bump_recovery() {
                    break;
                }
                while !self.at_eof()
                    && !matches!(
                        self.peek().kind,
                        TokenKind::Comma | TokenKind::RParen | TokenKind::Semi | TokenKind::RBrace
                    )
                {
                    self.bump();
                }
                if self.eat(&TokenKind::Comma).is_none() {
                    break;
                }
            }
            if self.pos == before && !self.at_eof() {
                self.bump();
                if !self.bump_recovery() {
                    break;
                }
            }
        }
        let end = if let Some(rp) = self.eat(&TokenKind::RParen) {
            rp.span.end
        } else {
            let sp = self.peek().span.clone();
            self.emit_syntax(
                sp,
                format!("unclosed argument list in call to `{callee}`"),
                "close the function call with `)`",
                format!("fn:{}:call:{callee}:rparen", self.current_fn),
                None,
            );
            self.prev_end()
        };
        Expr {
            kind: ExprKind::Call {
                module,
                callee,
                callee_span,
                args,
            },
            span: start..end,
        }
    }
}

use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_prefix_path(
        &mut self,
        start: usize,
        origin: Option<Arc<MacroOrigin>>,
        allow_struct: bool,
    ) -> Option<Expr> {
        if matches!(
            self.peek().kind,
            TokenKind::Ident(_) | TokenKind::ColonColon
        ) {
            let _leading = self.eat(&TokenKind::ColonColon);
            let mut segments = Vec::new();
            loop {
                let sstart = self.cur_span().start;
                let Some((name, _)) = self.expect_ident("identifier") else {
                    break;
                };
                let mut args = Vec::new();
                // Turbofish `::<T>`
                if self.at(&TokenKind::ColonColon) && self.peek_n(1).kind == TokenKind::Lt {
                    self.advance();
                    args = self.parse_generic_args();
                }
                let send = self.prev_end(sstart);
                segments.push(PathSegment {
                    name,
                    args,
                    span: self.span_from(sstart, send),
                });
                if !self.eat(&TokenKind::ColonColon) {
                    break;
                }
            }

            // Built-in or remaining macro call `name!(...)` / `name![...]` / `name!{...}`
            if self.eat(&TokenKind::Bang) {
                let mac_name = segments.last().map(|s| s.name.clone()).unwrap_or_default();
                let arg_tokens = self.collect_delimited_tokens();
                let end = self.prev_end(start);
                return Some(Expr {
                    kind: ExprKind::MacroCall {
                        name: mac_name,
                        args: arg_tokens,
                    },
                    span: self.span_from(start, end),
                    origin,
                });
            }

            // Struct literal `Path { x, y: expr, ..base }`
            if allow_struct && self.at(&TokenKind::LBrace) && self.looks_like_struct_literal() {
                self.advance(); // `{`
                let mut fields = Vec::new();
                let mut base = None;
                while !self.at_eof() && !self.at(&TokenKind::RBrace) {
                    if self.eat(&TokenKind::DotDot) {
                        base = Some(Box::new(self.parse_expr(true)));
                        let _ = self.eat(&TokenKind::Comma);
                        break;
                    }
                    let fstart = self.cur_span().start;
                    let Some((fname, fspan)) = self.expect_ident("field name") else {
                        break;
                    };
                    let fexpr = if self.eat(&TokenKind::Colon) {
                        self.parse_expr(true)
                    } else {
                        Expr {
                            kind: ExprKind::Path {
                                segments: vec![PathSegment {
                                    name: fname.clone(),
                                    args: Vec::new(),
                                    span: fspan.clone(),
                                }],
                            },
                            span: fspan.clone(),
                            origin: origin.clone(),
                        }
                    };
                    let fend = self.prev_end(fstart);
                    fields.push((fname, fexpr, self.span_from(fstart, fend)));
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBrace, "`}`");
                let end = self.prev_end(start);
                let path = segments.into_iter().map(|s| s.name).collect();
                return Some(Expr {
                    kind: ExprKind::StructLit { path, fields, base },
                    span: self.span_from(start, end),
                    origin,
                });
            }

            let end = self.prev_end(start);
            return Some(Expr {
                kind: ExprKind::Path { segments },
                span: self.span_from(start, end),
                origin,
            });
        }
        None
    }
}

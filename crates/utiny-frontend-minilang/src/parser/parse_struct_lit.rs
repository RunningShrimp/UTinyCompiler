use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_struct_lit(
        &mut self,
        module: Option<String>,
        name: String,
        name_span: Range<usize>,
        start: usize,
    ) -> Expr {
        self.bump(); // `{`
        let mut fields = Vec::new();
        while !self.at_eof() && self.peek().kind != TokenKind::RBrace {
            let before = self.pos;
            let (fname, fname_span) = match self.peek().kind.clone() {
                TokenKind::Ident(n) => {
                    let tok = self.bump();
                    (n, tok.span)
                }
                _ => {
                    let sp = self.peek().span.clone();
                    self.emit_syntax(
                        sp,
                        format!("expected field name in `{name}` struct literal"),
                        "write struct fields as `field: value`",
                        format!("fn:{}:struct_lit:{name}:field", self.current_fn),
                        None,
                    );
                    if !self.bump_recovery() {
                        break;
                    }
                    while !self.at_eof()
                        && !matches!(
                            self.peek().kind,
                            TokenKind::Comma | TokenKind::RBrace | TokenKind::Semi
                        )
                    {
                        self.bump();
                    }
                    if self.eat(&TokenKind::Comma).is_none() {
                        break;
                    }
                    continue;
                }
            };
            if self.eat(&TokenKind::Colon).is_none() {
                let sp = self.peek().span.clone();
                self.emit_syntax(
                    sp,
                    format!("expected `:` after field `{fname}` in `{name}` literal"),
                    "write `field: value`",
                    format!("fn:{}:struct_lit:{name}:{fname}:colon", self.current_fn),
                    None,
                );
                if !self.bump_recovery() {
                    break;
                }
                continue;
            }
            let value = self.parse_expr(true);
            fields.push(StructLitField {
                name: fname,
                name_span: fname_span,
                value,
            });
            if self.eat(&TokenKind::Comma).is_none() && self.peek().kind != TokenKind::RBrace {
                let sp = self.peek().span.clone();
                self.emit_syntax(
                    sp,
                    format!("expected `,` or `}}` in `{name}` struct literal"),
                    "separate struct literal fields with `,`",
                    format!("fn:{}:struct_lit:{name}:sep", self.current_fn),
                    None,
                );
                if !self.bump_recovery() {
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
        let end = if let Some(rb) = self.eat(&TokenKind::RBrace) {
            rb.span.end
        } else {
            let sp = self.peek().span.clone();
            self.emit_syntax(
                sp,
                format!("unclosed `{name}` struct literal"),
                "close the struct literal with `}`",
                format!("fn:{}:struct_lit:{name}:rbrace", self.current_fn),
                None,
            );
            self.prev_end()
        };
        Expr {
            kind: ExprKind::StructLit {
                module,
                name,
                name_span,
                fields,
            },
            span: start..end,
        }
    }
}

use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_atom(&mut self) -> Expr {
        let tok = self.cur().clone();
        match tok.kind {
            TokenKind::Ident(name) => {
                self.advance();
                Expr {
                    kind: ExprKind::Name(name),
                    span: tok.span,
                }
            }
            TokenKind::None => {
                self.advance();
                Expr {
                    kind: ExprKind::Constant(Constant::None),
                    span: tok.span,
                }
            }
            TokenKind::True => {
                self.advance();
                Expr {
                    kind: ExprKind::Constant(Constant::Bool(true)),
                    span: tok.span,
                }
            }
            TokenKind::False => {
                self.advance();
                Expr {
                    kind: ExprKind::Constant(Constant::Bool(false)),
                    span: tok.span,
                }
            }
            TokenKind::Ellipsis => {
                self.advance();
                Expr {
                    kind: ExprKind::Constant(Constant::Ellipsis),
                    span: tok.span,
                }
            }
            TokenKind::Int(dec) => {
                self.advance();
                Expr {
                    kind: ExprKind::Constant(Constant::Int(dec)),
                    span: tok.span,
                }
            }
            TokenKind::Float(f) => {
                self.advance();
                Expr {
                    kind: ExprKind::Constant(Constant::Float(f)),
                    span: tok.span,
                }
            }
            TokenKind::Imag(im) => {
                self.advance();
                Expr {
                    kind: ExprKind::Constant(Constant::Complex(0.0, im)),
                    span: tok.span,
                }
            }
            TokenKind::Bytes(mut bytes) => {
                let start = tok.span.start;
                self.advance();
                let mut end = tok.span.end;
                while let TokenKind::Bytes(next) = self.peek().clone() {
                    let t = self.advance();
                    bytes.extend_from_slice(&next);
                    end = t.span.end;
                }
                Expr {
                    kind: ExprKind::Constant(Constant::Bytes(bytes)),
                    span: start..end,
                }
            }
            TokenKind::Str(_) | TokenKind::FString { .. } => self.parse_string_concat(),
            TokenKind::LParen => self.parse_paren_expr(),
            TokenKind::LBracket => self.parse_list_or_comp(),
            TokenKind::LBrace => self.parse_dict_or_set(),
            _ => {
                self.err_syntax(
                    tok.span.clone(),
                    "expected an expression",
                    "write a valid Python expression",
                );
                if !self.at_eof()
                    && !matches!(
                        self.peek(),
                        TokenKind::Newline
                            | TokenKind::Dedent
                            | TokenKind::RParen
                            | TokenKind::RBracket
                            | TokenKind::RBrace
                            | TokenKind::Colon
                            | TokenKind::Comma
                    )
                {
                    self.advance();
                }
                Expr {
                    kind: ExprKind::Constant(Constant::None),
                    span: tok.span,
                }
            }
        }
    }

    fn parse_string_concat(&mut self) -> Expr {
        let start = self.cur_span().start;
        let mut end = start;
        let mut has_fstring = false;
        let mut raw_pieces: Vec<Token> = Vec::new();
        while matches!(self.peek(), TokenKind::Str(_) | TokenKind::FString { .. }) {
            let t = self.advance();
            end = t.span.end;
            if matches!(t.kind, TokenKind::FString { .. }) {
                has_fstring = true;
            }
            raw_pieces.push(t);
        }
        if !has_fstring {
            let mut combined = String::new();
            for p in raw_pieces {
                if let TokenKind::Str(s) = p.kind {
                    combined.push_str(&s);
                }
            }
            return Expr {
                kind: ExprKind::Constant(Constant::Str(combined)),
                span: start..end,
            };
        }
        let mut parts = Vec::new();
        for p in raw_pieces {
            match p.kind {
                TokenKind::Str(s) => {
                    if !s.is_empty() {
                        parts.push(FStringPart::Literal(s));
                    }
                }
                TokenKind::FString {
                    raw,
                    content,
                    body_offset,
                } => {
                    self.parse_fstring_parts(&content, raw, body_offset, &mut parts);
                }
                _ => {}
            }
        }
        Expr {
            kind: ExprKind::JoinedStr(parts),
            span: start..end,
        }
    }
}

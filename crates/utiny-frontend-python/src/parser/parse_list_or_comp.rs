use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_list_or_comp(&mut self) -> Expr {
        let start = self.advance().span.start; // `[`
        if self.eat(&TokenKind::RBracket) {
            return Expr {
                kind: ExprKind::List(Vec::new()),
                span: start..self.prev_span().end,
            };
        }
        let first = self.parse_star_or_named_expr();
        if matches!(self.peek(), TokenKind::For) {
            let generators = self.parse_comprehensions();
            self.expect(&TokenKind::RBracket, "`]`");
            return Expr {
                kind: ExprKind::ListComp {
                    elt: Box::new(first),
                    generators,
                },
                span: start..self.prev_span().end,
            };
        }
        let mut elts = vec![first];
        while self.eat(&TokenKind::Comma) {
            if matches!(self.peek(), TokenKind::RBracket | TokenKind::Eof) {
                break;
            }
            elts.push(self.parse_star_or_named_expr());
        }
        self.expect(&TokenKind::RBracket, "`]`");
        Expr {
            kind: ExprKind::List(elts),
            span: start..self.prev_span().end,
        }
    }

    pub(super) fn parse_dict_or_set(&mut self) -> Expr {
        let start = self.advance().span.start; // `{`
        if self.eat(&TokenKind::RBrace) {
            return Expr {
                kind: ExprKind::Dict {
                    keys: Vec::new(),
                    values: Vec::new(),
                },
                span: start..self.prev_span().end,
            };
        }

        // `**mapping` unpack means definitely a dict
        if self.eat(&TokenKind::DoubleStar) {
            let first_val = self.parse_bitor();
            return self.finish_dict_literal(start, vec![None], vec![first_val]);
        }

        let first = self.parse_star_or_named_expr();
        if self.eat(&TokenKind::Colon) {
            let first_val = self.parse_expr();
            if matches!(self.peek(), TokenKind::For) {
                let generators = self.parse_comprehensions();
                self.expect(&TokenKind::RBrace, "`}`");
                return Expr {
                    kind: ExprKind::DictComp {
                        key: Box::new(first),
                        value: Box::new(first_val),
                        generators,
                    },
                    span: start..self.prev_span().end,
                };
            }
            return self.finish_dict_literal(start, vec![Some(first)], vec![first_val]);
        }

        if matches!(self.peek(), TokenKind::For) {
            let generators = self.parse_comprehensions();
            self.expect(&TokenKind::RBrace, "`}`");
            return Expr {
                kind: ExprKind::SetComp {
                    elt: Box::new(first),
                    generators,
                },
                span: start..self.prev_span().end,
            };
        }

        let mut elts = vec![first];
        while self.eat(&TokenKind::Comma) {
            if matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
                break;
            }
            elts.push(self.parse_star_or_named_expr());
        }
        self.expect(&TokenKind::RBrace, "`}`");
        Expr {
            kind: ExprKind::Set(elts),
            span: start..self.prev_span().end,
        }
    }

    fn finish_dict_literal(
        &mut self,
        start: usize,
        mut keys: Vec<Option<Expr>>,
        mut values: Vec<Expr>,
    ) -> Expr {
        while self.eat(&TokenKind::Comma) {
            if matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
                break;
            }
            if self.eat(&TokenKind::DoubleStar) {
                keys.push(None);
                values.push(self.parse_bitor());
            } else {
                let k = self.parse_expr();
                self.expect(&TokenKind::Colon, "`:`");
                let v = self.parse_expr();
                keys.push(Some(k));
                values.push(v);
            }
        }
        self.expect(&TokenKind::RBrace, "`}`");
        Expr {
            kind: ExprKind::Dict { keys, values },
            span: start..self.prev_span().end,
        }
    }

    pub(super) fn parse_comprehensions(&mut self) -> Vec<Comprehension> {
        let mut gens = Vec::new();
        while self.eat(&TokenKind::For) {
            let target = self.parse_star_targets();
            self.expect(&TokenKind::In, "`in`");
            let iter = self.parse_or();
            let mut ifs = Vec::new();
            while self.eat(&TokenKind::If) {
                ifs.push(self.parse_or());
            }
            gens.push(Comprehension { target, iter, ifs });
        }
        gens
    }

    pub(super) fn expect_ident(&mut self, label: &str) -> (String, Span) {
        match self.cur().clone() {
            Token {
                kind: TokenKind::Ident(name),
                span,
            } => {
                self.advance();
                (name, span)
            }
            other => {
                self.err_syntax(
                    other.span.clone(),
                    format!("expected {label}"),
                    format!("provide a valid Python identifier for {label}"),
                );
                (String::new(), other.span)
            }
        }
    }
}

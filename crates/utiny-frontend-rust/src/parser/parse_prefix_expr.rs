use super::*;

mod prefix_path;
mod prefix_unary;

impl<'a> Parser<'a> {
    pub(super) fn parse_prefix_expr(&mut self, allow_struct: bool) -> Expr {
        let start = self.cur_span().start;
        let origin = self.cur_origin();

        // Labeled loop or block: `'lbl: loop/while/for/{`
        if let TokenKind::Lifetime(lbl) = self.peek().kind.clone() {
            if self.peek_n(1).kind == TokenKind::Colon {
                self.advance();
                self.advance();
                return self.parse_labeled_expr(Some(lbl), start, origin);
            }
        }

        if self.at_kw("loop") || self.at_kw("while") || self.at_kw("for") {
            return self.parse_labeled_expr(None, start, origin);
        }

        if self.at_kw("if") {
            return self.parse_if_expr(start, origin);
        }

        if self.at_kw("match") {
            return self.parse_match_expr(start, origin);
        }

        if self.eat_kw("return") {
            let val = if self.can_start_expr() && !self.at(&TokenKind::Semi) {
                Some(Box::new(self.parse_expr(true)))
            } else {
                None
            };
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::Return(val),
                span: self.span_from(start, end),
                origin,
            };
        }

        if self.eat_kw("break") {
            let label = if let TokenKind::Lifetime(l) = self.peek().kind.clone() {
                self.advance();
                Some(l)
            } else {
                None
            };
            let value = if self.can_start_expr() && !self.at(&TokenKind::Semi) {
                Some(Box::new(self.parse_expr(allow_struct)))
            } else {
                None
            };
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::Break { label, value },
                span: self.span_from(start, end),
                origin,
            };
        }

        if self.eat_kw("continue") {
            let label = if let TokenKind::Lifetime(l) = self.peek().kind.clone() {
                self.advance();
                Some(l)
            } else {
                None
            };
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::Continue { label },
                span: self.span_from(start, end),
                origin,
            };
        }

        if self.at_kw("unsafe") && self.peek_n(1).kind == TokenKind::LBrace {
            self.advance();
            let block = self.parse_block();
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::UnsafeBlock(block),
                span: self.span_from(start, end),
                origin,
            };
        }

        if self.at_kw("async") && self.peek_n(1).kind == TokenKind::LBrace {
            self.advance();
            let block = self.parse_block();
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::AsyncBlock(block),
                span: self.span_from(start, end),
                origin,
            };
        }

        // Closures: `move |...| ...`, `|...| ...`, `|| ...`
        if (self.at_kw("move") && matches!(self.peek_n(1).kind, TokenKind::Pipe | TokenKind::OrOr))
            || self.at(&TokenKind::Pipe)
            || self.at(&TokenKind::OrOr)
        {
            return self.parse_closure_expr(start, origin, allow_struct);
        }

        // Prefix range `..end`, `..=end`, `..`
        if self.at(&TokenKind::DotDot) || self.at(&TokenKind::DotDotEq) {
            let inclusive = self.at(&TokenKind::DotDotEq);
            self.advance();
            let end_expr = if self.can_start_expr() {
                Some(Box::new(self.parse_expr_bp(5, allow_struct)))
            } else {
                None
            };
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::Range {
                    start: None,
                    end: end_expr,
                    inclusive,
                },
                span: self.span_from(start, end),
                origin,
            };
        }

        // Unary prefix operators
        if let Some(expr) = self.parse_prefix_unary(start, origin.clone(), allow_struct) {
            return expr;
        }

        // Block `{ ... }`
        if self.at(&TokenKind::LBrace) {
            let block = self.parse_block();
            let span = block.span.clone();
            return Expr {
                kind: ExprKind::Block { label: None, block },
                span,
                origin,
            };
        }

        // Parenthesized expression or tuple `(a, b)` or unit `()`
        if self.eat(&TokenKind::LParen) {
            if self.eat(&TokenKind::RParen) {
                return Expr {
                    kind: ExprKind::Tuple(Vec::new()),
                    span: self.span_from(start, self.prev_end(start)),
                    origin,
                };
            }
            let first = self.parse_expr(true);
            if self.eat(&TokenKind::Comma) {
                let mut elems = vec![first];
                while !self.at_eof() && !self.at(&TokenKind::RParen) {
                    elems.push(self.parse_expr(true));
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen, "`)`");
                let end = self.prev_end(start);
                return Expr {
                    kind: ExprKind::Tuple(elems),
                    span: self.span_from(start, end),
                    origin,
                };
            }
            self.expect(&TokenKind::RParen, "`)`");
            return first;
        }

        // Array literal `[a, b, c]` or `[val; N]`
        if self.eat(&TokenKind::LBracket) {
            if self.eat(&TokenKind::RBracket) {
                return Expr {
                    kind: ExprKind::Array(Vec::new()),
                    span: self.span_from(start, self.prev_end(start)),
                    origin,
                };
            }
            let first = self.parse_expr(true);
            if self.eat(&TokenKind::Semi) {
                let len = self.parse_expr(true);
                self.expect(&TokenKind::RBracket, "`]`");
                let end = self.prev_end(start);
                return Expr {
                    kind: ExprKind::ArrayRepeat {
                        elem: Box::new(first),
                        len: Box::new(len),
                    },
                    span: self.span_from(start, end),
                    origin,
                };
            }
            let mut elems = vec![first];
            while self.eat(&TokenKind::Comma) && !self.at(&TokenKind::RBracket) {
                elems.push(self.parse_expr(true));
            }
            self.expect(&TokenKind::RBracket, "`]`");
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::Array(elems),
                span: self.span_from(start, end),
                origin,
            };
        }

        // Literals
        if let Some(lit) = self.try_parse_expr_lit() {
            let end = self.prev_end(start);
            return Expr {
                kind: ExprKind::Lit(lit),
                span: self.span_from(start, end),
                origin,
            };
        }

        // Paths, macro invocations, struct literals
        if let Some(expr) = self.parse_prefix_path(start, origin.clone(), allow_struct) {
            return expr;
        }

        self.syntax_error(
            format!(
                "expected expression, found `{}`",
                self.peek().display_text()
            ),
            self.cur_span(),
            "provide a valid Rust expression",
        );
        if !matches!(
            self.peek().kind,
            TokenKind::Semi
                | TokenKind::RBrace
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::Comma
                | TokenKind::Eof
        ) {
            self.advance();
        }
        Expr {
            kind: ExprKind::Error,
            span: self.span_from(start, self.prev_end(start)),
            origin,
        }
    }
}

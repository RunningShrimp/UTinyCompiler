//! Named parenthesized declarator groups: array-of-ref/ptr `Ret (&name)[N]`
//! and the umbrella that also dispatches function pointers `Ret (*name)(Params)`.
use super::*;

impl<'a> Parser<'a> {
    /// Lookahead: `(` `&`|`&&`|`*` [const|volatile]* Ident `)` `[` — a
    /// parenthesized declarator group followed by an array suffix.
    fn array_ref_group_lookahead_ok(&self) -> bool {
        if !(matches!(
            self.peek_at(0),
            Some(Token {
                kind: TokenKind::Sym("("),
                ..
            })
        ) && matches!(
            self.peek_at(1),
            Some(Token {
                kind: TokenKind::Sym("&" | "&&" | "*"),
                ..
            })
        )) {
            return false;
        }
        let mut j = 2usize;
        while matches!(
            self.peek_at(j),
            Some(Token {
                kind: TokenKind::Kw("const" | "volatile"),
                ..
            })
        ) {
            j += 1;
        }
        if !matches!(
            self.peek_at(j),
            Some(Token {
                kind: TokenKind::Ident(_),
                ..
            })
        ) {
            return false;
        }
        j += 1;
        if !matches!(
            self.peek_at(j),
            Some(Token {
                kind: TokenKind::Sym(")"),
                ..
            })
        ) {
            return false;
        }
        j += 1;
        matches!(
            self.peek_at(j),
            Some(Token {
                kind: TokenKind::Sym("["),
                ..
            })
        )
    }

    /// `Ret (&name)[N]` / `Ret (*name)[N]`: parenthesized declarator whose
    /// group is followed by an array suffix. Returns the array type plus the
    /// inner declarator name and span.
    pub(super) fn try_parse_array_ref_declarator(
        &mut self,
        base: TypeExpr,
    ) -> Option<(TypeExpr, String, Span)> {
        if !self.array_ref_group_lookahead_ok() {
            return None;
        }
        let save = self.pos;
        let save_bag = self.bag.len();
        let parsed = self.array_ref_declarator_inner(base);
        if parsed.is_none() || self.bag.len() != save_bag {
            self.pos = save;
            return None;
        }
        parsed
    }

    fn array_ref_declarator_inner(&mut self, base: TypeExpr) -> Option<(TypeExpr, String, Span)> {
        let start = base.span.start;
        self.expect_sym("(").ok()?;
        let mut elem = base;
        loop {
            if self.consume_sym("&") {
                let sp = elem.span.start..self.prev_span().end;
                elem = TypeExpr {
                    kind: TypeExprKind::LValueRef(Box::new(elem)),
                    is_const: false,
                    is_volatile: false,
                    span: sp,
                };
            } else if self.consume_sym("&&") {
                let sp = elem.span.start..self.prev_span().end;
                elem = TypeExpr {
                    kind: TypeExprKind::RValueRef(Box::new(elem)),
                    is_const: false,
                    is_volatile: false,
                    span: sp,
                };
            } else if self.consume_sym("*") {
                let sp = elem.span.start..self.prev_span().end;
                elem = TypeExpr {
                    kind: TypeExprKind::Pointer {
                        pointee: Box::new(elem),
                    },
                    is_const: false,
                    is_volatile: false,
                    span: sp,
                };
            } else if self.consume_kw("const") {
                elem.is_const = true;
            } else if self.consume_kw("volatile") {
                elem.is_volatile = true;
            } else {
                break;
            }
        }
        let Some(Token {
            kind: TokenKind::Ident(name),
            span: nspan,
            ..
        }) = self.peek().cloned()
        else {
            return None;
        };
        self.pos += 1;
        self.expect_sym(")").ok()?;
        self.expect_sym("[").ok()?;
        let len = if self.peek_sym("]") {
            None
        } else {
            Some(Box::new(self.parse_expr().ok()?))
        };
        let end = self.expect_sym("]").ok()?.end;
        Some((
            TypeExpr {
                kind: TypeExprKind::Array {
                    elem: Box::new(elem),
                    len,
                },
                is_const: false,
                is_volatile: false,
                span: start..end,
            },
            name,
            nspan,
        ))
    }

    /// Umbrella: a parenthesized declarator group carrying an inner name,
    /// either a function pointer `Ret (*name)(Params)` or an array of
    /// ref/ptr `Ret (&name)[N]`.
    pub(super) fn try_parse_group_declarator(
        &mut self,
        base: TypeExpr,
    ) -> Option<(TypeExpr, String, Span)> {
        if let Some(found) = self.try_parse_fnptr_declarator(base.clone()) {
            return Some(found);
        }
        self.try_parse_array_ref_declarator(base)
    }
}

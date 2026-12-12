use super::*;

impl<'a> Parser<'a> {
    /// Function-pointer type suffix after a base type:
    /// `Ret (*)(Params)` or the trailing-return form `auto (*)(Params) -> Ret`.
    /// Guarded by a `( * [quals] [name]? ) (` lookahead; speculative: on any
    /// mismatch the token cursor is restored and `None` is returned without
    /// committing a diagnostic.
    pub(super) fn try_parse_fnptr_suffix(&mut self, base: TypeExpr) -> Option<TypeExpr> {
        if !self.fnptr_group_lookahead_ok() {
            return None;
        }
        let save = self.pos;
        let save_bag = self.bag.len();
        let parsed = self.fnptr_suffix_inner(base);
        if parsed.is_none() || self.bag.len() != save_bag {
            self.pos = save;
            return None;
        }
        parsed
    }

    fn fnptr_suffix_inner(&mut self, base: TypeExpr) -> Option<TypeExpr> {
        self.expect_sym("(").ok()?;
        while self.consume_sym("*") || self.consume_kw("const") || self.consume_kw("volatile") {}
        let _ = self.consume_any_ident(); // optional declarator name inside the group
        self.expect_sym(")").ok()?;
        let params = self.parse_param_list().ok()?;
        let ret = if self.consume_sym("->") {
            let t = self.parse_type_expr_base().ok()?;
            self.parse_ptr_ref_suffixes(t).ok()?
        } else {
            base
        };
        let span_start = ret.span.start;
        let span_end = self.prev_span().end;
        Some(TypeExpr {
            kind: TypeExprKind::FuncPtr {
                ret: Box::new(ret),
                params: params.into_iter().map(|p| p.ty).collect(),
            },
            is_const: false,
            is_volatile: false,
            span: span_start..span_end,
        })
    }

    /// Lookahead: does the `( *` group carry an inner declarator name?
    fn fnptr_group_has_name(&self) -> bool {
        let mut j = 2usize;
        while matches!(
            self.peek_at(j),
            Some(Token {
                kind: TokenKind::Sym("*" | "&" | "&&") | TokenKind::Kw("const" | "volatile"),
                ..
            })
        ) {
            j += 1;
        }
        matches!(
            self.peek_at(j),
            Some(Token {
                kind: TokenKind::Ident(_),
                ..
            })
        )
    }

    /// `Ret (*name)(Params)` declarator: returns the function-pointer type plus
    /// the inner declarator name and its span (the declared field/variable
    /// name). Unlike [`Self::try_parse_fnptr_suffix`] this preserves the name
    /// for the enclosing variable/field path instead of discarding it.
    pub(super) fn try_parse_fnptr_declarator(
        &mut self,
        base: TypeExpr,
    ) -> Option<(TypeExpr, String, Span)> {
        if !(self.fnptr_group_lookahead_ok() && self.fnptr_group_has_name()) {
            return None;
        }
        let save = self.pos;
        let save_bag = self.bag.len();
        let parsed = self.fnptr_declarator_inner(base);
        if parsed.is_none() || self.bag.len() != save_bag {
            self.pos = save;
            return None;
        }
        parsed
    }

    fn fnptr_declarator_inner(&mut self, base: TypeExpr) -> Option<(TypeExpr, String, Span)> {
        self.expect_sym("(").ok()?;
        while self.consume_sym("*") || self.consume_kw("const") || self.consume_kw("volatile") {}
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
        let params = self.parse_param_list().ok()?;
        let ret = if self.consume_sym("->") {
            let t = self.parse_type_expr_base().ok()?;
            self.parse_ptr_ref_suffixes(t).ok()?
        } else {
            base
        };
        let span_start = ret.span.start;
        let fpt = TypeExpr {
            kind: TypeExprKind::FuncPtr {
                ret: Box::new(ret),
                params: params.into_iter().map(|p| p.ty).collect(),
            },
            is_const: false,
            is_volatile: false,
            span: span_start..self.prev_span().end,
        };
        Some((fpt, name, nspan))
    }

    /// Cheap forward scan: `( *` then `const`/`volatile`/`*`/`&`/`&&` repeats,
    /// an optional identifier, `)`, and a required following `(`. Never
    /// consumes, never touches the diagnostic bag.
    fn fnptr_group_lookahead_ok(&self) -> bool {
        if !(matches!(
            self.peek_at(0),
            Some(Token {
                kind: TokenKind::Sym("("),
                ..
            })
        ) && matches!(
            self.peek_at(1),
            Some(Token {
                kind: TokenKind::Sym("*"),
                ..
            })
        )) {
            return false;
        }
        let mut j = 2usize;
        while matches!(
            self.peek_at(j),
            Some(Token {
                kind: TokenKind::Sym("*" | "&" | "&&") | TokenKind::Kw("const" | "volatile"),
                ..
            })
        ) {
            j += 1;
        }
        if matches!(
            self.peek_at(j),
            Some(Token {
                kind: TokenKind::Ident(_),
                ..
            })
        ) {
            j += 1;
        }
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
        // Base shape requires the parameter list to follow the group; nested
        // pointer groups `( * (* fp2) (...) )` re-enter via the suffix loop.
        matches!(
            self.peek_at(j),
            Some(Token {
                kind: TokenKind::Sym("("),
                ..
            })
        )
    }
}

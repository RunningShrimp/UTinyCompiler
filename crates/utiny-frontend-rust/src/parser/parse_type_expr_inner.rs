use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_type_expr_inner(&mut self, start: usize) -> TypeExpr {
        if self.eat(&TokenKind::Bang) {
            return TypeExpr {
                kind: TypeExprKind::Never,
                span: self.span_from(start, self.prev_end(start)),
            };
        }
        if self.eat(&TokenKind::Amp) {
            let lifetime = if let TokenKind::Lifetime(lt) = self.peek().kind.clone() {
                self.advance();
                Some(lt)
            } else {
                None
            };
            let mutable = self.eat_kw("mut");
            let inner = self.parse_type_expr();
            let end = self.prev_end(start);
            return TypeExpr {
                kind: TypeExprKind::Ref {
                    lifetime,
                    mutable,
                    inner: Box::new(inner),
                },
                span: self.span_from(start, end),
            };
        }
        if self.eat(&TokenKind::Star) {
            let mutable = if self.eat_kw("mut") {
                true
            } else {
                self.eat_kw("const");
                false
            };
            let inner = self.parse_type_expr();
            let end = self.prev_end(start);
            return TypeExpr {
                kind: TypeExprKind::RawPtr {
                    mutable,
                    inner: Box::new(inner),
                },
                span: self.span_from(start, end),
            };
        }
        if self.eat(&TokenKind::LBracket) {
            let elem = self.parse_type_expr();
            let kind = if self.eat(&TokenKind::Semi) {
                let len = self.parse_expr(true);
                TypeExprKind::Array {
                    elem: Box::new(elem),
                    len: Box::new(len),
                }
            } else {
                TypeExprKind::Slice(Box::new(elem))
            };
            self.expect(&TokenKind::RBracket, "`]`");
            let end = self.prev_end(start);
            return TypeExpr {
                kind,
                span: self.span_from(start, end),
            };
        }
        if self.eat(&TokenKind::LParen) {
            if self.eat(&TokenKind::RParen) {
                return TypeExpr {
                    kind: TypeExprKind::Unit,
                    span: self.span_from(start, self.prev_end(start)),
                };
            }
            let first = self.parse_type_expr();
            if self.eat(&TokenKind::Comma) {
                let mut elems = vec![first];
                while !self.at_eof() && !self.at(&TokenKind::RParen) {
                    elems.push(self.parse_type_expr());
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen, "`)`");
                let end = self.prev_end(start);
                return TypeExpr {
                    kind: TypeExprKind::Tuple(elems),
                    span: self.span_from(start, end),
                };
            }
            self.expect(&TokenKind::RParen, "`)`");
            return first;
        }
        if self.eat_kw("dyn") {
            let bounds = self.parse_type_bounds();
            let end = self.prev_end(start);
            return TypeExpr {
                kind: TypeExprKind::DynTrait(bounds),
                span: self.span_from(start, end),
            };
        }
        if self.eat_kw("impl") {
            let bounds = self.parse_type_bounds();
            let end = self.prev_end(start);
            return TypeExpr {
                kind: TypeExprKind::ImplTrait(bounds),
                span: self.span_from(start, end),
            };
        }
        if self.eat_kw("fn") {
            self.expect(&TokenKind::LParen, "`(`");
            let mut params = Vec::new();
            while !self.at_eof() && !self.at(&TokenKind::RParen) {
                params.push(self.parse_type_expr());
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RParen, "`)`");
            let ret = if self.eat(&TokenKind::Arrow) {
                Some(Box::new(self.parse_type_expr()))
            } else {
                None
            };
            let end = self.prev_end(start);
            return TypeExpr {
                kind: TypeExprKind::FnPtr { params, ret },
                span: self.span_from(start, end),
            };
        }
        // Qualified path `<T as Trait>::Item`
        if self.eat(&TokenKind::Lt) {
            let self_ty = self.parse_type_expr();
            let _ = self.eat_kw("as");
            let trait_path = self.parse_type_path();
            self.eat_gt_in_generics();
            self.expect(&TokenKind::ColonColon, "`::`");
            let assoc_name = self
                .expect_ident("associated type name")
                .map(|(n, _)| n)
                .unwrap_or_default();
            let end = self.prev_end(start);
            return TypeExpr {
                kind: TypeExprKind::QualifiedAssoc {
                    self_ty: Box::new(self_ty),
                    trait_path,
                    assoc_name,
                },
                span: self.span_from(start, end),
            };
        }
        if self.at_kw("_") {
            self.advance();
            return TypeExpr {
                kind: TypeExprKind::Infer,
                span: self.span_from(start, self.prev_end(start)),
            };
        }
        let path = self.parse_type_path();
        let span = path.span.clone();
        TypeExpr {
            kind: TypeExprKind::Path(path),
            span,
        }
    }

    pub(super) fn parse_type_path(&mut self) -> TypePath {
        let start = self.cur_span().start;
        let _ = self.eat(&TokenKind::ColonColon);
        let mut segments = Vec::new();
        loop {
            let sstart = self.cur_span().start;
            let Some((name, _)) = self.expect_ident("type name") else {
                break;
            };
            let args = if self.at(&TokenKind::Lt) {
                self.parse_generic_args()
            } else {
                Vec::new()
            };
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
        let end = self.prev_end(start);
        TypePath {
            segments,
            span: self.span_from(start, end),
        }
    }

    pub(super) fn parse_generic_args(&mut self) -> Vec<GenericArg> {
        if !self.eat(&TokenKind::Lt) {
            return Vec::new();
        }
        let mut args = Vec::new();
        while !self.at_eof() && !self.at(&TokenKind::Gt) && !self.at(&TokenKind::Shr) {
            if let TokenKind::Lifetime(lt) = self.peek().kind.clone() {
                self.advance();
                args.push(GenericArg::Lifetime(lt));
            } else if matches!(self.peek().kind, TokenKind::Ident(_))
                && self.peek_n(1).kind == TokenKind::Eq
            {
                let (name, _) = self.expect_ident("associated type name").unwrap();
                self.advance(); // `=`
                let ty = self.parse_type_expr();
                args.push(GenericArg::AssocBinding { name, ty });
            } else if matches!(
                self.peek().kind,
                TokenKind::IntLit { .. } | TokenKind::Minus
            ) {
                let expr = self.parse_expr(false);
                args.push(GenericArg::Const(expr));
            } else {
                let ty = self.parse_type_expr();
                args.push(GenericArg::Type(ty));
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        if !self.eat_gt_in_generics() {
            self.syntax_error(
                "expected `>` to close generic arguments",
                self.cur_span(),
                "close generic arguments with `>`",
            );
        }
        args
    }

    pub(super) fn parse_pattern(&mut self) -> Pattern {
        self.parse_pattern_mode(true)
    }

    /// Parses a pattern; `allow_or` controls top-level `A | B` alternation (disabled in
    /// closure parameter lists where `|` is the parameter-list delimiter).
    pub(super) fn parse_pattern_mode(&mut self, allow_or: bool) -> Pattern {
        let start = self.cur_span().start;
        if allow_or {
            let _ = self.eat(&TokenKind::Pipe); // optional leading `|` in Rust 2024
        }
        let first = self.parse_single_pattern();
        if allow_or && self.at(&TokenKind::Pipe) {
            let mut alts = vec![first];
            while self.eat(&TokenKind::Pipe) {
                alts.push(self.parse_single_pattern());
            }
            let end = self.prev_end(start);
            Pattern {
                kind: PatternKind::Or(alts),
                span: self.span_from(start, end),
            }
        } else {
            first
        }
    }

    pub(super) fn parse_single_pattern(&mut self) -> Pattern {
        let start = self.cur_span().start;
        if !self.check_depth() {
            return Pattern {
                kind: PatternKind::Wildcard,
                span: self.cur_span(),
            };
        }
        self.depth += 1;
        let res = self.parse_single_pattern_inner(start);
        self.depth -= 1;
        res
    }
}

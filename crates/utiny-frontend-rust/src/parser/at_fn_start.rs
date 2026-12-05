use super::*;

impl<'a> Parser<'a> {
    pub(super) fn at_fn_start(&self) -> bool {
        let mut offset = 0;
        loop {
            let tok = self.peek_n(offset);
            if tok.is_kw("const") || tok.is_kw("async") || tok.is_kw("unsafe") {
                offset += 1;
            } else if tok.is_kw("extern") {
                offset += 1;
                if matches!(self.peek_n(offset).kind, TokenKind::StrLit(_)) {
                    offset += 1;
                }
            } else {
                return tok.is_kw("fn");
            }
        }
    }

    pub(super) fn parse_use_tree(&mut self) -> Option<UseTree> {
        let start = self.cur_span().start;
        let _leading = self.eat(&TokenKind::ColonColon);
        let mut prefix = Vec::new();

        loop {
            if self.eat(&TokenKind::Star) {
                let end = self.prev_end(start);
                return Some(UseTree {
                    prefix,
                    kind: UseTreeKind::Glob,
                    span: self.span_from(start, end),
                });
            }
            if self.eat(&TokenKind::LBrace) {
                let mut children = Vec::new();
                while !self.at_eof() && !self.at(&TokenKind::RBrace) {
                    if let Some(child) = self.parse_use_tree() {
                        children.push(child);
                    } else {
                        break;
                    }
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBrace, "`}`");
                let end = self.prev_end(start);
                return Some(UseTree {
                    prefix,
                    kind: UseTreeKind::Group(children),
                    span: self.span_from(start, end),
                });
            }
            let (seg, _) = self.expect_ident("use path segment")?;
            prefix.push(seg);
            if self.eat(&TokenKind::ColonColon) {
                continue;
            }
            let alias = if self.eat_kw("as") {
                self.expect_ident("import alias").map(|(a, _)| a)
            } else {
                None
            };
            let end = self.prev_end(start);
            return Some(UseTree {
                prefix,
                kind: UseTreeKind::Simple(alias),
                span: self.span_from(start, end),
            });
        }
    }

    pub(super) fn parse_generics(&mut self) -> Generics {
        if !self.eat(&TokenKind::Lt) {
            return Generics::empty();
        }
        let mut params = Vec::new();
        while !self.at_eof() && !self.at(&TokenKind::Gt) && !self.at(&TokenKind::Shr) {
            let pstart = self.cur_span().start;
            if let TokenKind::Lifetime(lt_name) = self.peek().kind.clone() {
                self.advance();
                let mut bounds = Vec::new();
                if self.eat(&TokenKind::Colon) {
                    while let TokenKind::Lifetime(b) = self.peek().kind.clone() {
                        self.advance();
                        bounds.push(b);
                        if !self.eat(&TokenKind::Plus) {
                            break;
                        }
                    }
                }
                let pend = self.prev_end(pstart);
                params.push(GenericParam {
                    kind: GenericParamKind::Lifetime {
                        name: lt_name,
                        bounds,
                    },
                    span: self.span_from(pstart, pend),
                });
            } else if self.eat_kw("const") {
                let Some((name, _)) = self.expect_ident("const generic parameter") else {
                    break;
                };
                self.expect(&TokenKind::Colon, "`:`");
                let ty = self.parse_type_expr();
                let pend = self.prev_end(pstart);
                params.push(GenericParam {
                    kind: GenericParamKind::Const { name, ty },
                    span: self.span_from(pstart, pend),
                });
            } else {
                let Some((name, _)) = self.expect_ident("type parameter") else {
                    break;
                };
                let bounds = if self.eat(&TokenKind::Colon) {
                    self.parse_type_bounds()
                } else {
                    Vec::new()
                };
                let default = if self.eat(&TokenKind::Eq) {
                    Some(self.parse_type_expr())
                } else {
                    None
                };
                let pend = self.prev_end(pstart);
                params.push(GenericParam {
                    kind: GenericParamKind::Type {
                        name,
                        bounds,
                        default,
                    },
                    span: self.span_from(pstart, pend),
                });
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        if !self.eat_gt_in_generics() {
            self.syntax_error(
                "expected `>` to close generic parameters",
                self.cur_span(),
                "close `<...>` generic parameter list with `>`",
            );
        }
        Generics {
            params,
            where_clause: Vec::new(),
        }
    }

    pub(super) fn parse_where_clause(&mut self) -> Vec<WherePredicate> {
        if !self.eat_kw("where") {
            return Vec::new();
        }
        let mut preds = Vec::new();
        while !self.at_eof()
            && !self.at(&TokenKind::LBrace)
            && !self.at(&TokenKind::Semi)
            && !self.at(&TokenKind::Eq)
        {
            let start = self.cur_span().start;
            // Lifetime predicate `'a: 'b`
            if let TokenKind::Lifetime(_) = self.peek().kind {
                let lt_tok = self.advance();
                if self.eat(&TokenKind::Colon) {
                    while matches!(self.peek().kind, TokenKind::Lifetime(_)) {
                        self.advance();
                        if !self.eat(&TokenKind::Plus) {
                            break;
                        }
                    }
                }
                let _ = lt_tok;
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                continue;
            }
            let target_ty = self.parse_type_expr();
            self.expect(&TokenKind::Colon, "`:`");
            let bounds = self.parse_type_bounds();
            let end = self.prev_end(start);
            preds.push(WherePredicate {
                target_ty,
                bounds,
                span: self.span_from(start, end),
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        preds
    }

    pub(super) fn parse_type_bounds(&mut self) -> Vec<TypeBound> {
        let mut bounds = Vec::new();
        loop {
            let start = self.cur_span().start;
            if let TokenKind::Lifetime(_) = self.peek().kind {
                self.advance();
                if !self.eat(&TokenKind::Plus) {
                    break;
                }
                continue;
            }
            let _maybe_sized = self.eat(&TokenKind::Question);
            let is_hrtb = if self.at_kw("for") && self.peek_n(1).kind == TokenKind::Lt {
                self.advance();
                let _ = self.parse_generics();
                true
            } else {
                false
            };
            if !matches!(
                self.peek().kind,
                TokenKind::Ident(_) | TokenKind::ColonColon
            ) {
                break;
            }
            let path = self.parse_type_path();
            // Handle `Fn(&'a i32) -> R` sugar in trait bounds
            if self.at(&TokenKind::LParen) {
                self.skip_balanced_group();
                if self.eat(&TokenKind::Arrow) {
                    let _ = self.parse_type_expr();
                }
            }
            let end = self.prev_end(start);
            bounds.push(TypeBound {
                is_hrtb,
                path,
                span: self.span_from(start, end),
            });
            if !self.eat(&TokenKind::Plus) {
                break;
            }
        }
        bounds
    }
}

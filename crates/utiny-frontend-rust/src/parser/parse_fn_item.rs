use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_fn_item(&mut self, require_body: bool) -> Option<FnItem> {
        let start = self.cur_span().start;
        let mut is_const = false;
        let mut is_async = false;
        let mut is_unsafe = false;
        let mut is_extern = false;
        loop {
            if self.eat_kw("const") {
                is_const = true;
            } else if self.eat_kw("async") {
                is_async = true;
            } else if self.eat_kw("unsafe") {
                is_unsafe = true;
            } else if self.eat_kw("extern") {
                is_extern = true;
                if matches!(self.peek().kind, TokenKind::StrLit(_)) {
                    self.advance();
                }
            } else {
                break;
            }
        }
        if !self.eat_kw("fn") {
            return None;
        }
        let (name, _) = self.expect_ident("function name")?;
        let mut generics = self.parse_generics();
        self.expect(&TokenKind::LParen, "`(`");
        let mut params = Vec::new();
        while !self.at_eof() && !self.at(&TokenKind::RParen) {
            if let Some(p) = self.parse_fn_param() {
                params.push(p);
            } else {
                break;
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen, "`)`");
        let ret_ty = if self.eat(&TokenKind::Arrow) {
            Some(self.parse_type_expr())
        } else {
            None
        };
        generics.where_clause = self.parse_where_clause();
        let sig_end = self.prev_end(start);
        let sig_span = self.span_from(start, sig_end);

        let body = if self.at(&TokenKind::LBrace) {
            Some(self.parse_block())
        } else if self.eat(&TokenKind::Semi) {
            None
        } else {
            if require_body {
                self.syntax_error(
                    "expected `{` for function body",
                    self.cur_span(),
                    "provide a `{ ... }` function body",
                );
            }
            None
        };
        let end = self.prev_end(start);
        Some(FnItem {
            name,
            is_const,
            is_async,
            is_unsafe,
            is_extern,
            generics,
            params,
            ret_ty,
            body,
            sig_span,
            span: self.span_from(start, end),
        })
    }

    fn parse_fn_param(&mut self) -> Option<FnParam> {
        let start = self.cur_span().start;
        // `&self`, `&'a self`, `&mut self`, `&'a mut self`
        if self.at(&TokenKind::Amp) {
            let mut look = 1;
            if matches!(self.peek_n(look).kind, TokenKind::Lifetime(_)) {
                look += 1;
            }
            if self.peek_n(look).is_kw("mut") {
                look += 1;
            }
            if self.peek_n(look).is_kw("self") {
                self.advance();
                let lifetime = if let TokenKind::Lifetime(lt) = self.peek().kind.clone() {
                    self.advance();
                    Some(lt)
                } else {
                    None
                };
                let is_mut = self.eat_kw("mut");
                self.advance(); // `self`
                let end = self.prev_end(start);
                let sp = self.span_from(start, end);
                let self_ty = TypeExpr {
                    kind: TypeExprKind::Ref {
                        lifetime,
                        mutable: is_mut,
                        inner: Box::new(TypeExpr {
                            kind: TypeExprKind::Path(TypePath {
                                segments: vec![PathSegment {
                                    name: "Self".to_owned(),
                                    args: Vec::new(),
                                    span: sp.clone(),
                                }],
                                span: sp.clone(),
                            }),
                            span: sp.clone(),
                        }),
                    },
                    span: sp.clone(),
                };
                return Some(FnParam {
                    pat: Pattern {
                        kind: PatternKind::Binding {
                            by_ref: false,
                            mutable: false,
                            mut_span: None,
                            name: "self".to_owned(),
                            subpat: None,
                        },
                        span: sp.clone(),
                    },
                    ty: self_ty,
                    is_self: true,
                    self_kind: Some(SelfKind::Ref { is_mut }),
                    span: sp,
                });
            }
        }
        // `self` / `mut self` / `self: Type`
        if self.at_kw("self") || (self.at_kw("mut") && self.peek_n(1).is_kw("self")) {
            let mut_span = if self.at_kw("mut") {
                let ms = self.cur_span();
                self.advance();
                Some(ms)
            } else {
                None
            };
            let is_mut = mut_span.is_some();
            self.advance(); // `self`
            let ty = if self.eat(&TokenKind::Colon) {
                self.parse_type_expr()
            } else {
                let end = self.prev_end(start);
                let sp = self.span_from(start, end);
                TypeExpr {
                    kind: TypeExprKind::Path(TypePath {
                        segments: vec![PathSegment {
                            name: "Self".to_owned(),
                            args: Vec::new(),
                            span: sp.clone(),
                        }],
                        span: sp.clone(),
                    }),
                    span: sp,
                }
            };
            let end = self.prev_end(start);
            let sp = self.span_from(start, end);
            return Some(FnParam {
                pat: Pattern {
                    kind: PatternKind::Binding {
                        by_ref: false,
                        mutable: is_mut,
                        mut_span,
                        name: "self".to_owned(),
                        subpat: None,
                    },
                    span: sp.clone(),
                },
                ty,
                is_self: true,
                self_kind: Some(SelfKind::Value { is_mut }),
                span: sp,
            });
        }

        let pat = self.parse_pattern();
        self.expect(&TokenKind::Colon, "`:`");
        let ty = self.parse_type_expr();
        let end = self.prev_end(start);
        Some(FnParam {
            pat,
            ty,
            is_self: false,
            self_kind: None,
            span: self.span_from(start, end),
        })
    }

    pub(super) fn parse_struct_item(&mut self) -> Option<StructItem> {
        let start = self.cur_span().start;
        self.eat_kw("struct");
        let (name, _) = self.expect_ident("struct name")?;
        let mut generics = self.parse_generics();
        generics.where_clause = self.parse_where_clause();
        let kind = if self.eat(&TokenKind::LBrace) {
            let mut fields = Vec::new();
            while !self.at_eof() && !self.at(&TokenKind::RBrace) {
                let _attrs = self.parse_outer_attrs();
                let fstart = self.cur_span().start;
                let fvis = self.parse_visibility();
                let Some((fname, _)) = self.expect_ident("struct field name") else {
                    self.recover_to_stmt_boundary();
                    break;
                };
                self.expect(&TokenKind::Colon, "`:`");
                let fty = self.parse_type_expr();
                let fend = self.prev_end(fstart);
                fields.push(FieldDef {
                    vis: fvis,
                    name: fname,
                    ty: fty,
                    span: self.span_from(fstart, fend),
                });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RBrace, "`}`");
            StructKind::Named(fields)
        } else if self.eat(&TokenKind::LParen) {
            let mut fields = Vec::new();
            while !self.at_eof() && !self.at(&TokenKind::RParen) {
                let _attrs = self.parse_outer_attrs();
                let fstart = self.cur_span().start;
                let fvis = self.parse_visibility();
                let fty = self.parse_type_expr();
                let fend = self.prev_end(fstart);
                fields.push(TupleFieldDef {
                    vis: fvis,
                    ty: fty,
                    span: self.span_from(fstart, fend),
                });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RParen, "`)`");
            if generics.where_clause.is_empty() {
                generics.where_clause = self.parse_where_clause();
            }
            self.expect(&TokenKind::Semi, "`;`");
            StructKind::Tuple(fields)
        } else {
            self.expect(&TokenKind::Semi, "`;` or `{`");
            StructKind::Unit
        };
        let end = self.prev_end(start);
        Some(StructItem {
            name,
            generics,
            kind,
            span: self.span_from(start, end),
        })
    }
}

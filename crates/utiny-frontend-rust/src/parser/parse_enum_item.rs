use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_enum_item(&mut self) -> Option<EnumItem> {
        let start = self.cur_span().start;
        self.eat_kw("enum");
        let (name, _) = self.expect_ident("enum name")?;
        let mut generics = self.parse_generics();
        generics.where_clause = self.parse_where_clause();
        if !self.expect(&TokenKind::LBrace, "`{`") {
            return None;
        }
        let mut variants = Vec::new();
        while !self.at_eof() && !self.at(&TokenKind::RBrace) {
            let _attrs = self.parse_outer_attrs();
            let vstart = self.cur_span().start;
            let Some((vname, _)) = self.expect_ident("enum variant name") else {
                self.recover_to_stmt_boundary();
                break;
            };
            let vkind = if self.eat(&TokenKind::LParen) {
                let mut tys = Vec::new();
                while !self.at_eof() && !self.at(&TokenKind::RParen) {
                    tys.push(self.parse_type_expr());
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen, "`)`");
                VariantKind::Tuple(tys)
            } else if self.eat(&TokenKind::LBrace) {
                let mut fields = Vec::new();
                while !self.at_eof() && !self.at(&TokenKind::RBrace) {
                    let _fattrs = self.parse_outer_attrs();
                    let fstart = self.cur_span().start;
                    let fvis = self.parse_visibility();
                    let Some((fname, _)) = self.expect_ident("variant field name") else {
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
                VariantKind::Struct(fields)
            } else {
                VariantKind::Unit
            };
            let discriminant = if self.eat(&TokenKind::Eq) {
                Some(self.parse_expr(true))
            } else {
                None
            };
            let vend = self.prev_end(vstart);
            variants.push(VariantDef {
                name: vname,
                kind: vkind,
                discriminant,
                span: self.span_from(vstart, vend),
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.prev_end(start);
        Some(EnumItem {
            name,
            generics,
            variants,
            span: self.span_from(start, end),
        })
    }

    pub(super) fn parse_trait_item(&mut self) -> Option<TraitItem> {
        let start = self.cur_span().start;
        self.eat_kw("trait");
        let (name, _) = self.expect_ident("trait name")?;
        let mut generics = self.parse_generics();
        let supertraits = if self.eat(&TokenKind::Colon) {
            self.parse_type_bounds()
        } else {
            Vec::new()
        };
        generics.where_clause = self.parse_where_clause();
        if !self.expect(&TokenKind::LBrace, "`{`") {
            return None;
        }
        let mut assoc_types = Vec::new();
        let mut methods = Vec::new();
        while !self.at_eof() && !self.at(&TokenKind::RBrace) {
            let before = self.pos;
            let _attrs = self.parse_outer_attrs();
            if self.eat_kw("type") {
                let astart = self.cur_span().start;
                if let Some((aname, _)) = self.expect_ident("associated type name") {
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
                    self.expect(&TokenKind::Semi, "`;`");
                    let aend = self.prev_end(astart);
                    assoc_types.push(AssocTypeDecl {
                        name: aname,
                        bounds,
                        default,
                        span: self.span_from(astart, aend),
                    });
                }
            } else if self.eat_kw("const") {
                let _ = self.expect_ident("associated const name");
                let _ = self.eat(&TokenKind::Colon);
                let _ = self.parse_type_expr();
                if self.eat(&TokenKind::Eq) {
                    let _ = self.parse_expr(true);
                }
                self.expect(&TokenKind::Semi, "`;`");
            } else if self.at_fn_start() {
                if let Some(m) = self.parse_fn_item(false) {
                    methods.push(m);
                }
            } else {
                self.syntax_error(
                    format!(
                        "unexpected token `{}` inside trait block",
                        self.peek().display_text()
                    ),
                    self.cur_span(),
                    "declare trait methods or associated types",
                );
                self.recover_to_stmt_boundary();
            }
            if self.pos == before && !self.at(&TokenKind::RBrace) {
                self.advance();
            }
        }
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.prev_end(start);
        Some(TraitItem {
            name,
            generics,
            supertraits,
            assoc_types,
            methods,
            span: self.span_from(start, end),
        })
    }

    pub(super) fn parse_impl_item(&mut self) -> Option<ImplItem> {
        let start = self.cur_span().start;
        self.eat_kw("impl");
        let mut generics = self.parse_generics();
        let first_ty = self.parse_type_expr();
        let (trait_ref, self_ty) = if self.eat_kw("for") {
            let tr = match first_ty.kind {
                TypeExprKind::Path(tp) => Some(tp),
                _ => {
                    self.syntax_error(
                        "expected trait path before `for` in `impl` header",
                        first_ty.span.clone(),
                        "write `impl TraitName for TypeName { ... }`",
                    );
                    None
                }
            };
            (tr, self.parse_type_expr())
        } else {
            (None, first_ty)
        };
        generics.where_clause = self.parse_where_clause();
        if !self.expect(&TokenKind::LBrace, "`{`") {
            return None;
        }
        let mut items = Vec::new();
        while !self.at_eof() && !self.at(&TokenKind::RBrace) {
            let before = self.pos;
            let attrs = self.parse_outer_attrs();
            let ivis = self.parse_visibility();
            if self.eat_kw("type") {
                let astart = self.cur_span().start;
                if let Some((aname, _)) = self.expect_ident("associated type name") {
                    self.expect(&TokenKind::Eq, "`=`");
                    let ty = self.parse_type_expr();
                    self.expect(&TokenKind::Semi, "`;`");
                    let aend = self.prev_end(astart);
                    if !is_cfg_test_disabled(&attrs) {
                        items.push(ImplAssocItem::TypeAlias {
                            name: aname,
                            ty,
                            span: self.span_from(astart, aend),
                        });
                    }
                }
            } else if self.at_kw("const") && !self.peek_n(1).is_kw("fn") {
                let cstart = self.cur_span().start;
                self.advance();
                if let Some((cname, _)) = self.expect_ident("associated const name") {
                    self.expect(&TokenKind::Colon, "`:`");
                    let ty = self.parse_type_expr();
                    self.expect(&TokenKind::Eq, "`=`");
                    let expr = self.parse_expr(true);
                    self.expect(&TokenKind::Semi, "`;`");
                    let cend = self.prev_end(cstart);
                    if !is_cfg_test_disabled(&attrs) {
                        items.push(ImplAssocItem::Const {
                            name: cname,
                            ty,
                            expr,
                            span: self.span_from(cstart, cend),
                        });
                    }
                }
            } else if self.at_fn_start() {
                if let Some(func) = self.parse_fn_item(true) {
                    if !is_cfg_test_disabled(&attrs) {
                        items.push(ImplAssocItem::Fn(func, ivis));
                    }
                }
            } else {
                self.syntax_error(
                    format!(
                        "unexpected token `{}` inside impl block",
                        self.peek().display_text()
                    ),
                    self.cur_span(),
                    "declare methods, associated types, or associated constants in `impl`",
                );
                self.recover_to_stmt_boundary();
            }
            if self.pos == before && !self.at(&TokenKind::RBrace) {
                self.advance();
            }
        }
        self.expect(&TokenKind::RBrace, "`}`");
        let end = self.prev_end(start);
        Some(ImplItem {
            generics,
            trait_ref,
            self_ty,
            items,
            span: self.span_from(start, end),
        })
    }

    pub(super) fn parse_type_expr(&mut self) -> TypeExpr {
        let start = self.cur_span().start;
        if !self.check_depth() {
            return TypeExpr {
                kind: TypeExprKind::Infer,
                span: self.cur_span(),
            };
        }
        self.depth += 1;
        let res = self.parse_type_expr_inner(start);
        self.depth -= 1;
        res
    }
}

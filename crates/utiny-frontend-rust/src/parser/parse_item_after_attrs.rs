use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_item_after_attrs(
        &mut self,
        attrs: Vec<Attr>,
        start: usize,
        origin: Option<Arc<MacroOrigin>>,
    ) -> Option<Item> {
        let vis = self.parse_visibility();

        if self.eat_kw("mod") {
            let (name, _) = self.expect_ident("module name")?;
            if self.eat(&TokenKind::Semi) {
                let end = self.prev_end(start);
                return Some(Item {
                    attrs,
                    vis,
                    kind: ItemKind::Mod { name, items: None },
                    span: self.span_from(start, end),
                    origin,
                });
            }
            if self.expect(&TokenKind::LBrace, "`{` or `;`") {
                let mut inner_items = Vec::new();
                while !self.at_eof() && !self.at(&TokenKind::RBrace) {
                    let before = self.pos;
                    if let Some(it) = self.parse_item() {
                        if !is_cfg_test_disabled(&it.attrs) {
                            inner_items.push(it);
                        }
                    }
                    if self.pos == before && !self.at(&TokenKind::RBrace) {
                        self.advance();
                    }
                }
                self.expect(&TokenKind::RBrace, "`}`");
                let end = self.prev_end(start);
                return Some(Item {
                    attrs,
                    vis,
                    kind: ItemKind::Mod {
                        name,
                        items: Some(inner_items),
                    },
                    span: self.span_from(start, end),
                    origin,
                });
            }
            return None;
        }

        if self.eat_kw("use") {
            let tree = self.parse_use_tree()?;
            self.expect(&TokenKind::Semi, "`;`");
            let end = self.prev_end(start);
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Use(tree),
                span: self.span_from(start, end),
                origin,
            });
        }

        if self.at_kw("extern") && self.peek_n(1).is_kw("crate") {
            self.advance();
            self.advance();
            let (name, _) = self.expect_ident("crate name")?;
            let alias = if self.eat_kw("as") {
                self.expect_ident("crate alias").map(|(a, _)| a)
            } else {
                None
            };
            self.expect(&TokenKind::Semi, "`;`");
            let end = self.prev_end(start);
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::ExternCrate { name, alias },
                span: self.span_from(start, end),
                origin,
            });
        }

        if self.eat_kw("union") {
            let _ = self.expect_ident("union name");
            let _ = self.parse_generics();
            let _ = self.parse_where_clause();
            if self.at(&TokenKind::LBrace) {
                self.skip_balanced_group();
            }
            let end = self.prev_end(start);
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Unsupported {
                    reason: "`union` untagged memory access is outside the Safe Rust 2024 specification (recognized_unsupported)".to_owned(),
                },
                span: self.span_from(start, end),
                origin,
            });
        }

        if self.at_kw("struct") {
            let st = self.parse_struct_item()?;
            let span = st.span.clone();
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Struct(st),
                span,
                origin,
            });
        }

        if self.at_kw("enum") {
            let en = self.parse_enum_item()?;
            let span = en.span.clone();
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Enum(en),
                span,
                origin,
            });
        }

        if self.at_kw("trait") || (self.at_kw("unsafe") && self.peek_n(1).is_kw("trait")) {
            let is_unsafe = self.eat_kw("unsafe");
            let tr = self.parse_trait_item()?;
            let span = tr.span.clone();
            if is_unsafe {
                return Some(Item {
                    attrs,
                    vis,
                    kind: ItemKind::Unsupported {
                        reason: "`unsafe trait` is outside the Safe Rust 2024 specification (recognized_unsupported)".to_owned(),
                    },
                    span,
                    origin,
                });
            }
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Trait(tr),
                span,
                origin,
            });
        }

        if self.at_kw("impl") || (self.at_kw("unsafe") && self.peek_n(1).is_kw("impl")) {
            let is_unsafe = self.eat_kw("unsafe");
            let imp = self.parse_impl_item()?;
            let span = imp.span.clone();
            if is_unsafe {
                return Some(Item {
                    attrs,
                    vis,
                    kind: ItemKind::Unsupported {
                        reason: "`unsafe impl` is outside the Safe Rust 2024 specification (recognized_unsupported)".to_owned(),
                    },
                    span,
                    origin,
                });
            }
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Impl(imp),
                span,
                origin,
            });
        }

        if self.eat_kw("type") {
            let (name, _) = self.expect_ident("type alias name")?;
            let mut generics = self.parse_generics();
            generics.where_clause = self.parse_where_clause();
            let ty = if self.eat(&TokenKind::Eq) {
                Some(self.parse_type_expr())
            } else {
                None
            };
            self.expect(&TokenKind::Semi, "`;`");
            let end = self.prev_end(start);
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::TypeAlias { name, generics, ty },
                span: self.span_from(start, end),
                origin,
            });
        }

        if self.at_kw("const") && !self.peek_n(1).is_kw("fn") && !self.peek_n(1).is_kw("unsafe") {
            self.advance();
            let (name, _) = self.expect_ident("constant name")?;
            self.expect(&TokenKind::Colon, "`:`");
            let ty = self.parse_type_expr();
            let expr = if self.eat(&TokenKind::Eq) {
                Some(self.parse_expr(true))
            } else {
                None
            };
            self.expect(&TokenKind::Semi, "`;`");
            let end = self.prev_end(start);
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Const { name, ty, expr },
                span: self.span_from(start, end),
                origin,
            });
        }

        if self.eat_kw("static") {
            let is_mut = self.eat_kw("mut");
            let (name, _) = self.expect_ident("static name")?;
            self.expect(&TokenKind::Colon, "`:`");
            let ty = self.parse_type_expr();
            self.expect(&TokenKind::Eq, "`=`");
            let expr = self.parse_expr(true);
            self.expect(&TokenKind::Semi, "`;`");
            let end = self.prev_end(start);
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Static {
                    is_mut,
                    name,
                    ty,
                    expr,
                },
                span: self.span_from(start, end),
                origin,
            });
        }

        // Function (with optional `const`, `async`, `unsafe`, `extern "ABI"`)
        if self.at_fn_start() {
            let func = self.parse_fn_item(true)?;
            let span = func.span.clone();
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Fn(func),
                span,
                origin,
            });
        }

        // `extern "C" { ... }` block (recognized_unsupported)
        if self.at_kw("extern") {
            self.advance();
            if matches!(self.peek().kind, TokenKind::StrLit(_)) {
                self.advance();
            }
            if self.at(&TokenKind::LBrace) {
                self.skip_balanced_group();
            }
            let end = self.prev_end(start);
            return Some(Item {
                attrs,
                vis,
                kind: ItemKind::Unsupported {
                    reason: "`extern` FFI blocks are outside the Safe Rust 2024 specification (recognized_unsupported)".to_owned(),
                },
                span: self.span_from(start, end),
                origin,
            });
        }

        // Item-position unexpanded macro call (e.g. unknown macro or empty `;`)
        if self.eat(&TokenKind::Semi) {
            return None;
        }

        self.syntax_error(
            format!("expected item, found `{}`", self.peek().display_text()),
            self.cur_span(),
            "declare a valid Rust item (`fn`, `struct`, `enum`, `trait`, `impl`, `mod`, `use`, `const`, or `type`)",
        );
        self.recover_to_item_boundary();
        None
    }
}

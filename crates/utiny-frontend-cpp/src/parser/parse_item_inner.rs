use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_item_inner(&mut self) -> Result<Option<Item>, ()> {
        let start = self.cur_span().start;
        let _ = self.parse_attributes();

        // Unsupported C++20 modules / asm at top level
        if self.peek_kw("export") || self.peek_ident("module") {
            let sp = self.cur_span();
            self.pos += 1;
            while !self.at_end() && !self.peek_sym(";") && !self.peek_sym("{") {
                self.pos += 1;
            }
            let end = self.cur_span().end;
            let _ = self.consume_sym(";");
            return Ok(Some(Item::Unsupported {
                feature: "cpp20_modules".to_owned(),
                msg: "C++20 Modules (`export module`) are outside deterministic VM scope"
                    .to_owned(),
                span: sp.start..end,
            }));
        }
        if self.peek_kw("asm") {
            let sp = self.cur_span();
            self.pos += 1;
            self.skip_balanced_parens_or_until_semi();
            return Ok(Some(Item::Unsupported {
                feature: "inline_asm".to_owned(),
                msg: "inline assembly (`asm`) is outside deterministic VM scope".to_owned(),
                span: sp,
            }));
        }

        // C++17 `inline namespace` and `inline` before an out-of-line
        // qualified member definition: see `parse_item_kw_skips.rs`.
        let ns_was_inline = self.peek_inline_namespace();
        self.skip_inline_specifier_prefixes();

        // namespace [a::b] { ... }
        if self.consume_kw("namespace") {
            let mut names = Vec::new();
            if self.peek_sym("{") {
                names.push(None);
            } else {
                let (first, _) = self.expect_ident()?;
                // namespace alias: `namespace foo = bar::baz;`
                if self.consume_sym("=") {
                    let _ = self.parse_qualified_name(false)?;
                    let _ = self.expect_sym(";");
                    return Ok(None);
                }
                names.push(Some(first));
                while self.consume_sym("::") {
                    let (seg, _) = self.expect_ident()?;
                    names.push(Some(seg));
                }
            }
            self.expect_sym("{")?;
            let inner_items = self.parse_items_until(Some("}"));
            let end = self.expect_sym("}")?.end;
            let mut cur = inner_items;
            for nm in names.into_iter().rev() {
                cur = vec![Item::Namespace {
                    name: nm,
                    is_inline: ns_was_inline,
                    items: cur,
                    span: start..end,
                }];
            }
            return Ok(cur.into_iter().next());
        }

        // static_assert(cond [, msg]);
        if self.consume_kw("static_assert") {
            self.expect_sym("(")?;
            let cond = self.parse_expr_no_comma()?;
            let msg = if self.consume_sym(",") {
                if let Some(Token {
                    kind: TokenKind::StrLit(b),
                    ..
                }) = self.peek().cloned()
                {
                    self.pos += 1;
                    Some(String::from_utf8_lossy(&b).into_owned())
                } else {
                    None
                }
            } else {
                None
            };
            self.expect_sym(")")?;
            let end = self.expect_sym(";")?.end;
            return Ok(Some(Item::StaticAssert {
                cond,
                msg,
                span: start..end,
            }));
        }

        // using ...
        if self.consume_kw("using") {
            if self.consume_kw("namespace") {
                let qn = self.parse_qualified_name(false)?;
                let end = self.expect_sym(";")?.end;
                let path = qn.segments.into_iter().map(|s| s.name).collect();
                return Ok(Some(Item::UsingNamespace {
                    path,
                    span: start..end,
                }));
            }
            // Check `using Alias = Type;` vs `using ns::Sym;`
            let save = self.pos;
            if let Some((alias_name, _)) = self.consume_any_ident() {
                if self.consume_sym("=") {
                    let target = self.parse_type_expr()?;
                    let end = self.expect_sym(";")?.end;
                    self.known_types.insert(alias_name.clone());
                    return Ok(Some(Item::UsingAlias {
                        name: alias_name,
                        template_params: Vec::new(),
                        target,
                        span: start..end,
                    }));
                }
            }
            self.pos = save;
            let qn = self.parse_qualified_name(false)?;
            let end = self.expect_sym(";")?.end;
            if let Some(last) = qn.segments.last() {
                self.known_types.insert(last.name.clone());
            }
            let path = qn.segments.into_iter().map(|s| s.name).collect();
            return Ok(Some(Item::UsingDecl {
                path,
                span: start..end,
            }));
        }

        // extern "C" { ... } or extern "C" decl
        if self.peek_kw("extern")
            && matches!(
                self.peek_at(1),
                Some(Token {
                    kind: TokenKind::StrLit(_),
                    ..
                })
            )
        {
            self.pos += 1;
            let abi = match self.peek().cloned() {
                Some(Token {
                    kind: TokenKind::StrLit(b),
                    ..
                }) => {
                    self.pos += 1;
                    String::from_utf8_lossy(&b).into_owned()
                }
                _ => "C".to_owned(),
            };
            let prev_ec = self.in_extern_c;
            self.in_extern_c = abi == "C";
            if self.consume_sym("{") {
                let items = self.parse_items_until(Some("}"));
                let end = self.expect_sym("}")?.end;
                self.in_extern_c = prev_ec;
                return Ok(Some(Item::ExternBlock {
                    abi,
                    items,
                    span: start..end,
                }));
            } else {
                let inner = self.parse_item()?;
                self.in_extern_c = prev_ec;
                return Ok(inner.map(|it| Item::ExternBlock {
                    abi,
                    items: vec![it],
                    span: start..self.prev_span().end,
                }));
            }
        }

        // extern template explicit instantiation declaration:
        // `extern template [decl-head] name<Args>(params) -> T;`
        // It never has a body; parse and drop (no lowering impact).
        if self.try_extern_template_skip()? {
            return Ok(None);
        }

        // template <...>
        let template_params = if self.try_explicit_instantiation_skip()? {
            return Ok(None);
        } else if self.peek_kw("template") {
            let mut params = self.parse_template_params()?;
            // Stacked template headers on out-of-line member definitions:
            // `template <class T> template <class C> Ret Outer<T>::inner(...) {}`
            while self.peek_kw("template")
                && matches!(self.peek_at(1), Some(t) if t.kind == TokenKind::Sym("<"))
            {
                params.extend(self.parse_template_params()?);
            }
            for p in &params {
                if let TemplateParam::Type { name, .. } = p {
                    self.known_types.insert(name.clone());
                }
            }
            // template using alias: `template <typename T> using Alias = ...;`
            if self.consume_kw("using") {
                let (alias_name, _) = self.expect_ident()?;
                self.expect_sym("=")?;
                let target = self.parse_type_expr()?;
                let end = self.expect_sym(";")?.end;
                self.known_types.insert(alias_name.clone());
                return Ok(Some(Item::UsingAlias {
                    name: alias_name,
                    template_params: params,
                    target,
                    span: start..end,
                }));
            }
            Some(params)
        } else {
            None
        };

        // typedef
        if self.consume_kw("typedef") {
            return self.parse_typedef(start).map(Some);
        }

        // enum [class|struct]
        if self.peek_kw("enum") {
            return self.parse_enum(start).map(Some);
        }

        // class / struct / union
        if self.peek_kw("class") || self.peek_kw("struct") || self.peek_kw("union") {
            // Disambiguate `struct Foo x;` / `struct Foo fn()` vs `struct Foo { ... };` / `struct Foo;`
            let save = self.pos;
            let is_class_def = self.looks_like_class_decl();
            self.pos = save;
            if is_class_def {
                let cd = self.parse_class_decl(start, template_params)?;
                let vars = self.parse_class_trailing_vars(&cd.name, cd.name_span.clone())?;
                if let Some(vars) = vars {
                    // [dcl.dcl] anonymous-class-with-declarator: keep BOTH —
                    // inline namespace wrapper registers the class; the variable
                    // takes the normal global-variable path (N-13).
                    return Ok(Some(Item::Namespace {
                        name: None,
                        is_inline: true,
                        items: vec![Item::Class(cd), Item::GlobalVar(vars)],
                        span: start..self.prev_span().end,
                    }));
                }
                return Ok(Some(Item::Class(cd)));
            }
        }

        // Function, out-of-line method/ctor/dtor, or global variable declaration
        self.parse_decl_item(start, template_params, None)
    }

    pub(super) fn looks_like_class_decl(&mut self) -> bool {
        self.pos += 1; // skip class/struct/union
        let _ = self.parse_attributes();
        if self.peek_sym("{") {
            return true;
        }
        if self.consume_any_ident().is_none() {
            return false;
        }
        // Optional partial specialization `<...>`
        if self.peek_sym("<") {
            let mut depth = 0_usize;
            while !self.at_end() {
                if self.peek_sym("<") {
                    depth += 1;
                    self.pos += 1;
                } else if self.peek_sym(">") {
                    depth = depth.saturating_sub(1);
                    self.pos += 1;
                    if depth == 0 {
                        break;
                    }
                } else if self.peek_sym(">>") {
                    depth = depth.saturating_sub(2);
                    self.pos += 1;
                    if depth == 0 {
                        break;
                    }
                } else {
                    self.pos += 1;
                }
            }
        }
        let _ = self.consume_ident_eq("final");
        self.peek_sym("{") || self.peek_sym(":") || self.peek_sym(";")
    }
}

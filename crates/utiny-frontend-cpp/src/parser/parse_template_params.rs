use super::*;

impl<'a> Parser<'a> {
    pub(super) fn parse_template_params(&mut self) -> Result<Vec<TemplateParam>, ()> {
        self.consume_kw("template");
        self.expect_sym("<")?;
        let mut params = Vec::new();
        while !self.at_end() && !self.peek_sym(">") && !self.peek_sym(">>") {
            let pstart = self.cur_span().start;
            if self.consume_kw("typename") || self.consume_kw("class") {
                // Skip optional parameter pack `...`
                let _ = self.consume_sym("...");
                let (name, _) = if let Some(pair) = self.consume_any_ident() {
                    pair
                } else {
                    (format!("__anon_T{}", params.len()), self.cur_span())
                };
                let default = if self.consume_sym("=") {
                    Some(self.parse_type_expr()?)
                } else {
                    None
                };
                let pend = self.prev_span().end;
                params.push(TemplateParam::Type {
                    name,
                    default,
                    span: pstart..pend,
                });
            } else {
                // Non-type template parameter (e.g. `size_t N = 3`, `int K`, `Json::Type tag`)
                let ty = self.parse_type_expr()?;
                // Optional named pack marker `bool... Tail` — accepted and
                // recorded as a plain parameter, same treatment as the
                // `typename...` pack above.
                let _ = self.consume_sym("...");
                let (name, _) = if let Some(pair) = self.consume_any_ident() {
                    pair
                } else {
                    (format!("__anon_N{}", params.len()), self.cur_span())
                };
                let default = if self.consume_sym("=") {
                    Some(self.parse_template_arg_expr()?)
                } else {
                    None
                };
                let pend = self.prev_span().end;
                params.push(TemplateParam::NonType {
                    ty,
                    name,
                    default,
                    span: pstart..pend,
                });
            }
            if !self.consume_sym(",") {
                break;
            }
        }
        if !self.consume_template_gt() {
            self.err_here("expected `>` to close template parameter list");
            return Err(());
        }
        // Optional C++20 `requires (...)` clause skipped cleanly if simple or flagged
        if self.consume_kw("requires") {
            let _ = self.parse_expr_no_comma();
        }
        Ok(params)
    }

    pub(super) fn parse_template_args(&mut self) -> Result<Vec<TemplateArg>, ()> {
        self.expect_sym("<")?;
        let mut args = Vec::new();
        while !self.at_end() && !self.peek_sym(">") && !self.peek_sym(">>") && !self.peek_sym(">>=")
        {
            // Speculatively try type argument first if it looks like a type and ends cleanly at `,` or `>`
            let save = self.pos;
            let save_err_len = self.bag.len();
            if self.starts_like_type_for_template_arg() {
                if let Ok(ty) = self.parse_type_expr() {
                    if self.bag.len() == save_err_len
                        && (self.peek_sym(",")
                            || self.peek_sym(">")
                            || self.peek_sym(">>")
                            || self.peek_sym(">>="))
                    {
                        args.push(TemplateArg::Type(ty));
                        // Pack-expansion marker on a type argument (`X<Ts...>`).
                        let _ = self.consume_sym("...");
                        if !self.consume_sym(",") {
                            break;
                        }
                        continue;
                    }
                }
            }
            self.pos = save;
            let expr = self.parse_template_arg_expr()?;
            args.push(TemplateArg::Expr(expr));
            // Pack-expansion marker on a value argument (`X<N...>` is rare
            // but `Args...` inside a dependent list follows the same shape).
            let _ = self.consume_sym("...");
            if !self.consume_sym(",") {
                break;
            }
        }
        if !self.consume_template_gt() {
            self.err_here("expected `>` to close template argument list");
            return Err(());
        }
        Ok(args)
    }

    pub(super) fn starts_like_type_for_template_arg(&self) -> bool {
        let Some(tok) = self.peek() else {
            return false;
        };
        match &tok.kind {
            TokenKind::Kw(
                "void" | "bool" | "char" | "char8_t" | "char16_t" | "char32_t" | "wchar_t"
                | "short" | "int" | "long" | "signed" | "unsigned" | "float" | "double" | "const"
                | "volatile" | "struct" | "class" | "enum" | "typename" | "auto" | "decltype",
            ) => true,
            TokenKind::Sym("::") => true,
            TokenKind::Ident(id) => {
                // If followed by binary operator other than `*`/`&`/`::`/`<`/`>`/`,`, it's an expression (e.g. `N - 1`)!
                if let Some(next) = self.peek_at(1) {
                    if matches!(
                        next.kind,
                        TokenKind::Sym(
                            "+" | "-" | "/" | "%" | "==" | "!=" | "<=" | ">=" | "<<" | "&&" | "||"
                        )
                    ) {
                        return false;
                    }
                    if matches!(next.kind, TokenKind::Sym("*" | "&" | "&&" | "<")) {
                        return true;
                    }
                    if matches!(next.kind, TokenKind::Sym("::")) {
                        // Could be `std::string` (type) OR `Json::NUMBER` (enum value)!
                        // Check if last segment is a known type or uppercase enum const
                        let mut j = 0;
                        let mut last_id = id.as_str();
                        while let Some(Token {
                            kind: TokenKind::Sym("::"),
                            ..
                        }) = self.peek_at(j + 1)
                        {
                            if let Some(Token {
                                kind: TokenKind::Ident(seg),
                                ..
                            }) = self.peek_at(j + 2)
                            {
                                last_id = seg.as_str();
                                j += 2;
                            } else {
                                break;
                            }
                        }
                        if matches!(
                            self.peek_at(j + 1),
                            Some(Token {
                                kind: TokenKind::Sym("<" | "*" | "&" | "&&"),
                                ..
                            })
                        ) {
                            return true;
                        }
                        return self.known_types.contains(last_id)
                            || !last_id
                                .chars()
                                .all(|c| c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit());
                    }
                }
                self.known_types.contains(id) || id.chars().next().is_some_and(char::is_uppercase)
            }
            _ => false,
        }
    }

    pub(super) fn parse_typedef(&mut self, start: usize) -> Result<Item, ()> {
        let mut target = self.parse_type_expr()?;
        let (name, _) = self.expect_ident()?;
        while self.consume_sym("[") {
            let len = if !self.peek_sym("]") {
                Some(Box::new(self.parse_expr()?))
            } else {
                None
            };
            let end = self.expect_sym("]")?.end;
            target = TypeExpr {
                kind: TypeExprKind::Array {
                    elem: Box::new(target),
                    len,
                },
                is_const: false,
                is_volatile: false,
                span: start..end,
            };
        }
        let end = self.expect_sym(";")?.end;
        self.known_types.insert(name.clone());
        Ok(Item::Typedef {
            name,
            target,
            span: start..end,
        })
    }

    pub(super) fn parse_enum(&mut self, start: usize) -> Result<Item, ()> {
        self.consume_kw("enum");
        let is_class = self.consume_kw("class") || self.consume_kw("struct");
        let name = if let Some((n, _)) = self.consume_any_ident() {
            self.known_types.insert(n.clone());
            n
        } else {
            format!("__anon_enum_{start}")
        };
        let underlying = if self.consume_sym(":") {
            Some(self.parse_type_expr()?)
        } else {
            None
        };
        let mut variants = Vec::new();
        if self.consume_sym("{") {
            while !self.at_end() && !self.peek_sym("}") {
                let (vname, vspan) = self.expect_ident()?;
                let val = if self.consume_sym("=") {
                    Some(self.parse_expr_no_comma()?)
                } else {
                    None
                };
                variants.push(EnumVariant {
                    name: vname,
                    value: val,
                    span: vspan,
                });
                if !self.consume_sym(",") {
                    break;
                }
            }
            self.expect_sym("}")?;
        }
        let end = self.expect_sym(";")?.end;
        Ok(Item::Enum {
            name,
            is_class,
            underlying,
            variants,
            span: start..end,
        })
    }
}

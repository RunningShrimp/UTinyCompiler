use super::*;

impl DeclParser {
    pub(super) fn parse_top_level(
        &mut self,
        visible: &mut BTreeMap<String, Signature>,
        env: &mut C11TypeEnv,
    ) -> C11Result<Option<FunctionDecl>> {
        let mut decl_attrs =
            parse_c23_attributes(&self.tokens, &mut self.index, &self.file, self.source_len)?;
        if self.peek_kw("_Static_assert") || self.peek_kw("static_assert") {
            parse_static_assert_decl(
                &self.tokens,
                &mut self.index,
                &self.file,
                self.source_len,
                env,
            )?;
            return Ok(None);
        }
        let mut is_static = false;
        let mut is_constexpr = false;
        while self.tokens.get(self.index).is_some() {
            let a =
                parse_c23_attributes(&self.tokens, &mut self.index, &self.file, self.source_len)?;
            decl_attrs.merge(a);
            let Some(tok) = self.tokens.get(self.index) else {
                break;
            };
            match &tok.kind {
                TokenKind::Keyword(k) if k == "static" => {
                    is_static = true;
                    self.index += 1;
                }
                TokenKind::Keyword(k) if k == "constexpr" => {
                    is_constexpr = true;
                    self.index += 1;
                }
                TokenKind::Keyword(k)
                    if matches!(k.as_str(), "extern" | "inline" | "_Noreturn") =>
                {
                    if k == "_Noreturn" {
                        decl_attrs.noreturn = true;
                    }
                    self.index += 1;
                }
                TokenKind::Ident(id) if matches!(id.as_str(), "__inline" | "__inline__") => {
                    self.index += 1;
                }
                _ => break,
            }
        }
        let (base_ret, mut base_quals) = parse_type_specifier_with_quals(
            &self.tokens,
            &mut self.index,
            &self.file,
            self.source_len,
            env,
        )?;
        if is_constexpr {
            base_quals.is_const = true;
        }
        if self.consume_sym(";") {
            return Ok(None);
        }
        let (return_type, _ptr_quals) = parse_pointer_stars(
            base_ret.clone(),
            base_quals,
            &self.tokens,
            &mut self.index,
            &self.file,
            env,
        )?;
        // Support file-scope function pointer variable declarations: `static void *(*__malloc)(size_t) = NULL;`
        if matches!(
            (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
            (
                Some(Token { kind: TokenKind::Symbol(a), .. }),
                Some(Token { kind: TokenKind::Symbol(b), .. })
            ) if a == "(" && b == "*"
        ) {
            let (fp_name, fp_ty, fp_quals, fp_span) = parse_declarator(
                return_type,
                base_quals,
                &self.tokens,
                &mut self.index,
                &self.file,
                self.source_len,
                env,
            )?;
            let init_tokens = if self.consume_sym("=") {
                let start = self.index;
                let mut depth = 0usize;
                while let Some(t) = self.tokens.get(self.index) {
                    match &t.kind {
                        TokenKind::Symbol(s) if matches!(s.as_str(), "{" | "(" | "[") => depth += 1,
                        TokenKind::Symbol(s) if matches!(s.as_str(), "}" | ")" | "]") => {
                            depth = depth.saturating_sub(1)
                        }
                        TokenKind::Symbol(s) if depth == 0 && s == ";" => break,
                        _ => {}
                    }
                    self.index += 1;
                }
                Some(self.tokens[start..self.index].to_vec())
            } else {
                None
            };
            self.expect_sym(";")?;
            self.globals.push(GlobalVarDecl {
                name: fp_name,
                ty: fp_ty,
                quals: fp_quals,
                init_tokens,
                span: fp_span,
            });
            return Ok(None);
        }
        let (name, name_span) = self.expect_ident()?;
        // If not followed by `(`, parse one or more file-scope variable declarations!
        if !self.peek_sym("(") {
            let mut cur_name = name;
            let mut cur_span = name_span;
            let mut cur_ty = return_type;
            let mut cur_quals = base_quals;
            loop {
                // Support unsized `arr[] = { ... }` as well as `[N]` / `[M][N]`
                let unsized_elem = if matches!(
                    (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
                    (
                        Some(Token { kind: TokenKind::Symbol(a), .. }),
                        Some(Token { kind: TokenKind::Symbol(b), .. })
                    ) if a == "[" && b == "]"
                ) {
                    self.index += 2;
                    Some(cur_ty.clone())
                } else {
                    cur_ty = parse_array_suffixes(
                        cur_ty,
                        &self.tokens,
                        &mut self.index,
                        &self.file,
                        self.source_len,
                        env,
                    )?;
                    None
                };
                let init_tokens = if self.consume_sym("=") {
                    let start = self.index;
                    let mut depth = 0usize;
                    while let Some(t) = self.tokens.get(self.index) {
                        match &t.kind {
                            TokenKind::Symbol(s) if matches!(s.as_str(), "{" | "(" | "[") => {
                                depth += 1
                            }
                            TokenKind::Symbol(s) if matches!(s.as_str(), "}" | ")" | "]") => {
                                depth = depth.saturating_sub(1)
                            }
                            TokenKind::Symbol(s)
                                if depth == 0 && matches!(s.as_str(), ";" | ",") =>
                            {
                                break;
                            }
                            _ => {}
                        }
                        self.index += 1;
                    }
                    Some(self.tokens[start..self.index].to_vec())
                } else {
                    None
                };
                if let Some(elem_ty) = unsized_elem {
                    let count = init_tokens
                        .as_deref()
                        .map(count_brace_init_items)
                        .unwrap_or(1)
                        .max(1);
                    cur_ty = C11Type::Array(Box::new(elem_ty), count as u64);
                    env.intern_ir(&cur_ty);
                }
                if is_constexpr {
                    let Some(ref itoks) = init_tokens else {
                        return Err(self.error_at(
                            cur_span,
                            "E-C23-CONSTEXPR",
                            "constexpr object declaration requires a constant initializer",
                            "type_check",
                        ));
                    };
                    if cur_ty.is_integer() {
                        let mut cidx = 0usize;
                        let Ok(val) =
                            parse_const_i128(itoks, &mut cidx, &self.file, self.source_len, env)
                        else {
                            return Err(self.error_at(
                                cur_span,
                                "E-C23-CONSTEXPR",
                                "constexpr object initializer must be a compile-time constant expression",
                                "type_check",
                            ));
                        };
                        if cidx != itoks.len() {
                            return Err(self.error_at(
                                cur_span,
                                "E-C23-CONSTEXPR",
                                "constexpr object initializer must be a compile-time constant expression",
                                "type_check",
                            ));
                        }
                        env.constexpr_vals
                            .insert(cur_name.clone(), (cur_ty.clone(), val));
                    }
                }
                self.globals.push(GlobalVarDecl {
                    name: cur_name,
                    ty: cur_ty,
                    quals: cur_quals,
                    init_tokens,
                    span: cur_span,
                });
                if !self.consume_sym(",") {
                    break;
                }
                let (nt, nq) = parse_pointer_stars(
                    base_ret.clone(),
                    base_quals,
                    &self.tokens,
                    &mut self.index,
                    &self.file,
                    env,
                )?;
                let (nn, ns) = self.expect_ident()?;
                cur_ty = nt;
                cur_quals = nq;
                cur_name = nn;
                cur_span = ns;
            }
            self.expect_sym(";")?;
            return Ok(None);
        }
        self.expect_sym("(")?;
        let mut params = Vec::new();
        let mut is_variadic = false;
        if matches!(
            (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
            (
                Some(Token { kind: TokenKind::Keyword(k), .. }),
                Some(Token { kind: TokenKind::Symbol(s), .. })
            ) if k == "void" && s == ")"
        ) {
            self.index += 2;
        } else if !self.consume_sym(")") {
            loop {
                if self.consume_sym("...") {
                    is_variadic = true;
                    self.expect_sym(")")?;
                    break;
                }
                let pattrs = parse_c23_attributes(
                    &self.tokens,
                    &mut self.index,
                    &self.file,
                    self.source_len,
                )?;
                let (pbase, pquals) = parse_type_specifier_with_quals(
                    &self.tokens,
                    &mut self.index,
                    &self.file,
                    self.source_len,
                    env,
                )?;
                let (raw_pname, pty, final_quals, pspan) = parse_param_declarator(
                    pbase,
                    pquals,
                    &self.tokens,
                    &mut self.index,
                    &self.file,
                    self.source_len,
                    env,
                )?;
                let pattrs_post = parse_c23_attributes(
                    &self.tokens,
                    &mut self.index,
                    &self.file,
                    self.source_len,
                )?;
                let is_unnamed = raw_pname.is_empty();
                let pname = if is_unnamed {
                    format!("__unnamed_param_{}", params.len())
                } else {
                    raw_pname
                };
                let maybe_unused = is_unnamed || pattrs.maybe_unused || pattrs_post.maybe_unused;
                if pty == C11Type::Void {
                    return Err(self.error_at(
                        pspan,
                        "E-TYPE-INCOMPLETE",
                        "parameter cannot have incomplete type void",
                        "type_check",
                    ));
                }
                utiny_frontend_spi::local_slot_limit(&self.file, pspan.clone(), params.len())?;
                if !is_unnamed {
                    if let Some(prev) = params.iter().find(|p: &&Parameter| p.name == pname) {
                        let mut err = self.error_at(
                            pspan,
                            "E-C11-DUPLICATE-PARAMETER",
                            "parameter name is declared more than once",
                            "type_check",
                        );
                        err.related.push(RelatedSpan::new(
                            self.file.clone(),
                            prev.span.start,
                            prev.span.end,
                            "previous parameter",
                        ));
                        return Err(err);
                    }
                }
                params.push(Parameter {
                    name: pname,
                    ty: pty,
                    quals: final_quals,
                    span: pspan,
                    maybe_unused,
                });
                if self.consume_sym(")") {
                    break;
                }
                self.expect_sym(",")?;
            }
        }

        let signature = Signature {
            name: name.clone(),
            params: params.iter().map(|p| p.ty.clone()).collect(),
            return_type,
            is_variadic,
        };
        env.fn_attrs
            .entry(name.clone())
            .or_default()
            .merge(decl_attrs);
        visible.insert(name, signature.clone());
        if self.consume_sym(";") {
            return Ok(Some(FunctionDecl {
                signature,
                params,
                body: None,
                body_span: None,
                span: name_span,
                file: self.file.clone(),
                visible: visible.clone(),
                is_static,
                attrs: decl_attrs,
            }));
        }

        let body_start_idx = self.index;
        let open_span = self.expect_sym("{")?;
        let mut depth = 1_usize;
        while depth > 0 {
            let tok = self.tokens.get(self.index).ok_or_else(|| {
                self.error_at(self.current_span(), "E-C11-SYNTAX", "expected '}'", "parse")
            })?;
            match &tok.kind {
                TokenKind::Symbol(s) if s == "{" => depth += 1,
                TokenKind::Symbol(s) if s == "}" => depth -= 1,
                _ => {}
            }
            self.index += 1;
        }
        let body_end = self.tokens[self.index - 1].span.end;
        let body_tokens = self.tokens[body_start_idx..self.index].to_vec();
        Ok(Some(FunctionDecl {
            signature,
            params,
            body: Some(body_tokens),
            body_span: Some(open_span.start..body_end),
            span: name_span,
            file: self.file.clone(),
            visible: visible.clone(),
            is_static,
            attrs: decl_attrs,
        }))
    }
}

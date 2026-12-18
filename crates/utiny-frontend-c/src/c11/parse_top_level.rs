use super::*;

mod merge_global_redecl_fn;
mod params;
mod variable_decl;

impl DeclParser {
    pub(super) fn parse_top_level(
        &mut self,
        sig_log: &mut Vec<(String, Signature)>,
        unit_log: usize,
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
        // File-scope basic asm (`asm(".text\n");`): kernel init.h and
        // export.h emit top-level asm blocks; parse and drop them (no
        // executable content at file scope).
        if self.peek_kw("asm") || self.peek_kw("__asm__") || self.peek_kw("__asm") {
            self.index += 1;
            while matches!(
                self.tokens.get(self.index),
                Some(Token {
                    kind: TokenKind::Keyword(k),
                    ..
                }) if matches!(k.as_str(), "volatile" | "inline" | "goto")
            ) {
                self.index += 1;
            }
            self.expect_sym("(")?;
            let mut depth = 1usize;
            while depth > 0 {
                match self.tokens.get(self.index) {
                    Some(Token {
                        kind: TokenKind::Symbol(s),
                        ..
                    }) if s == "(" => depth += 1,
                    Some(Token {
                        kind: TokenKind::Symbol(s),
                        ..
                    }) if s == ")" => depth -= 1,
                    Some(_) => {}
                    None => break,
                }
                self.index += 1;
            }
            self.consume_sym(";");
            return Ok(None);
        }
        let mut is_static = false;
        let mut is_constexpr = false;
        let mut is_extern = false;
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
                    if k == "extern" {
                        is_extern = true;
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
        // GNU attributes may sit between the declaration specifiers and the
        // declarator (`void __attribute__((...)) fn(void);`) or trail a
        // complete struct body (`} __attribute__((packed));`); the specifier
        // loop only covers the pre-type position, so consume the rest here.
        while is_declaration_attribute_start(&self.tokens, self.index) {
            consume_declaration_attribute(
                &self.tokens,
                &mut self.index,
                &self.file,
                self.source_len,
            )?;
        }
        if self.consume_sym(";") {
            return Ok(None);
        }
        // GNU attributes and reserved gap idents may sit between the
        // declaration specifiers and the declarator, among the pointer
        // stars (`struct s * __attribute__((aligned(1))) *p;`,
        // fs/mount.h:71) or ahead of them (`note_buf_t __percpu
        // *crash_notes`, mm/percpu.c); one loop covers every interleaving.
        let (return_type, _ptr_quals) = parse_pointer_stars_with_attrs(
            base_ret.clone(),
            base_quals,
            &self.tokens,
            &mut self.index,
            &self.file,
            self.source_len,
            env,
        )?;
        // A completed specifier plus trailing GNU attributes and no declarator
        // is a tagged struct/enum definition (text-patching.h
        // `struct patched_insn { ... } __attribute__((packed));`): consume the
        // empty declaration instead of demanding a declarator identifier.
        if self.consume_sym(";") {
            return Ok(None);
        }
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
            // GNU attributes may trail the declarator before `=`/`;`.
            while is_declaration_attribute_start(&self.tokens, self.index) {
                consume_declaration_attribute(
                    &self.tokens,
                    &mut self.index,
                    &self.file,
                    self.source_len,
                )?;
            }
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
            // Registered so `typeof(*name)` (static_call) resolves, not `int`.
            env.global_var_types.insert(fp_name.clone(), fp_ty.clone());
            self.globals.push(GlobalVarDecl {
                name: fp_name,
                ty: fp_ty,
                quals: fp_quals,
                init_tokens,
                is_extern_interface: false,
                span: fp_span,
            });
            return Ok(None);
        }
        let (name, name_span) = self.expect_ident()?;
        // If not followed by `(`, parse one or more file-scope variable declarations!
        if !self.peek_sym("(") {
            return self.parse_file_scope_variables(
                name,
                name_span,
                return_type,
                base_quals,
                base_ret,
                is_constexpr,
                is_extern,
                sig_log,
                env,
            );
        }
        self.expect_sym("(")?;
        let (params, is_variadic) = self.parse_param_list(env)?;

        let signature = Signature {
            name: name.clone(),
            params: params.iter().map(|p| p.ty.clone()).collect(),
            return_type,
            is_variadic,
        };
        // `typeof(fn)` (kernel EXPORT_SYMBOL idiom) needs the function's
        // own type: record it so the typeof ident fallback resolves to a
        // function pointer instead of `int`.
        env.fn_signatures.insert(
            name.clone(),
            C11Type::FuncPtr {
                params: signature.params.clone(),
                return_type: Box::new(signature.return_type.clone()),
            },
        );
        env.fn_attrs
            .entry(name.clone())
            .or_default()
            .merge(decl_attrs);
        // Append-only signature log: the compile loop folds the prefix up to
        // `visible_upto` when a body needs name resolution, so the snapshot
        // stays a two-usize record instead of a full map clone.
        sig_log.push((name, signature.clone()));
        // GNU attributes may trail the complete declarator (`void
        // panic(const char *fmt, ...) __attribute__((noreturn));`); skip
        // them before the `;` or `{` that ends the declaration.
        while is_declaration_attribute_start(&self.tokens, self.index) {
            consume_declaration_attribute(
                &self.tokens,
                &mut self.index,
                &self.file,
                self.source_len,
            )?;
        }
        let visible_upto = sig_log.len();
        if self.consume_sym(";") {
            return Ok(Some(FunctionDecl {
                signature,
                params,
                body: None,
                body_span: None,
                span: name_span,
                file: self.file.clone(),
                unit_log,
                visible_upto,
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
            unit_log,
            visible_upto,
            is_static,
            attrs: decl_attrs,
        }))
    }
}

use super::*;

mod auto_type_fn;
pub(super) mod consume_asm_label_fn;
mod finish_incomplete_array_fn;
mod fn_ptr_global_fn;
mod function_tentative_fn;
mod merge_global_redecl_fn;
mod params;
mod unsized_array_fn;
mod variable_decl;

impl DeclParser {
    pub(super) fn parse_top_level(
        &mut self,
        sig_log: &mut Vec<(String, Signature)>,
        unit_log: usize,
        env: &mut C11TypeEnv,
    ) -> C11Result<Option<FunctionDecl>> {
        if !self.pending_decls.is_empty() {
            return Ok(Some(self.pending_decls.remove(0)));
        }
        let mut decl_attrs =
            parse_leading_attrs(&self.tokens, &mut self.index, &self.file, self.source_len)?;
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
                parse_leading_attrs(&self.tokens, &mut self.index, &self.file, self.source_len)?;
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
        // GNU `__auto_type name = expr;` at file scope (AC-STD-NATIVE-14):
        // clang gnu11 accepts deduced file-scope objects (measured
        // 2026-12-18) and R2-01's mutable-file-scope gate was reworked to
        // shared GlobalCell storage (N-04), so deduction composes with the
        // ordinary globals path. W5-G (2026-12-18): cv qualifiers may lead
        // the deduced specifier (`volatile __auto_type g = 1;`); see
        // auto_type_fn for the qualifier-aware variable-shape probe.
        let (auto_preview, auto_lead_quals) =
            auto_type_fn::peek_auto_type_lead_quals(&self.tokens, self.index);
        if auto_type_fn::is_auto_type_var_decl(&self.tokens, auto_preview) {
            self.index = auto_preview;
            return self.parse_file_scope_auto_type(is_static, auto_lead_quals, env);
        }
        let (base_ret, mut base_quals) = parse_type_specifier_with_quals(
            &self.tokens,
            &mut self.index,
            &self.file,
            self.source_len,
            env,
        )?;
        // W9M-4b: restored before the stars parse and before each declarator
        // that reuses this specifier (declaration attributes may parse a
        // constant expression in between).
        let base_fn_type = env.specifier_is_fn_type;
        if is_constexpr {
            base_quals.is_const = true;
        }
        // GNU attributes may sit between the declaration specifiers and the
        // declarator (`void __attribute__((...)) fn(void);`) or trail a
        // complete struct body (`} __attribute__((packed));`); the specifier
        // loop only covers the pre-type position, so consume the rest here.
        while is_declaration_attribute_start(&self.tokens, self.index) {
            decl_attrs.merge(consume_declaration_attribute_attrs(
                &self.tokens,
                &mut self.index,
                &self.file,
                self.source_len,
            )?);
        }
        if self.consume_sym(";") {
            return Ok(None);
        }
        // GNU attributes and reserved gap idents may sit between the
        // declaration specifiers and the declarator, among the pointer
        // stars (`struct s * __attribute__((aligned(1))) *p;`,
        // fs/mount.h:71) or ahead of them (`note_buf_t __percpu
        // *crash_notes`, mm/percpu.c); one loop covers every interleaving.
        env.specifier_is_fn_type = base_fn_type;
        let (return_type, ptr_quals, had_stars) = parse_pointer_stars_with_attrs(
            base_ret.clone(),
            base_quals,
            &self.tokens,
            &mut self.index,
            &self.file,
            self.source_len,
            env,
        )?;
        env.declarator_fn_type = base_fn_type && !had_stars;
        // A completed specifier plus trailing GNU attributes and no declarator
        // is a tagged struct/enum definition (text-patching.h
        // `struct patched_insn { ... } __attribute__((packed));`): consume the
        // empty declaration instead of demanding a declarator identifier.
        if self.consume_sym(";") {
            return Ok(None);
        }
        // Support file-scope function pointer variable declarations:
        // `static void *(*__malloc)(size_t) = NULL;` (N-04 split: the parse
        // lives in `fn_ptr_global_fn`, the storage class flows through).
        // W5-K1 (B): `(` may carry GNU attrs before `*` (efi.h:1210 file-scope).
        if super::parse_declaration_attribute_fn::paren_declarator_starts_fn_ptr(
            &self.tokens,
            self.index,
        ) {
            // r18-c60: a leading `*` already collapsed the function-type
            // base; keep the parenthesized `*` as its own pointer layer.
            env.specifier_is_fn_type = base_fn_type && !had_stars;
            self.parse_fn_ptr_global(return_type, base_quals, is_static, env)?;
            return Ok(None);
        }
        let (name, name_span) = self.expect_ident()?;
        // If not followed by `(`, parse one or more file-scope variable declarations!
        if !self.peek_sym("(") {
            env.specifier_is_fn_type = base_fn_type;
            return self.parse_file_scope_variables(
                name,
                name_span,
                return_type,
                base_quals,
                ptr_quals,
                base_ret,
                is_constexpr,
                is_extern,
                is_static,
                sig_log,
                unit_log,
                env,
            );
        }
        self.expect_sym("(")?;
        let (params, is_variadic) = self.parse_param_list(env)?;

        // W5-B (C11 6.7.6.3): a function cannot return an incomplete array
        // type (clang: "function cannot return array type").
        if matches!(return_type, C11Type::IncompleteArray(_)) {
            return Err(self.error_at(
                name_span.clone(),
                "E-TYPE-INCOMPLETE",
                "function cannot return an incomplete array type",
                "type_check",
            ));
        }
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
                is_variadic: signature.is_variadic,
            },
        );
        // GNU attributes may trail the complete declarator (`void
        // panic(const char *fmt, ...) __attribute__((noreturn));`); consume
        // them before registering attrs/signature.
        while is_declaration_attribute_start(&self.tokens, self.index) {
            decl_attrs.merge(consume_declaration_attribute_attrs(
                &self.tokens,
                &mut self.index,
                &self.file,
                self.source_len,
            )?);
        }
        env.fn_attrs
            .entry(name.clone())
            .or_default()
            .merge(decl_attrs);
        // Append-only signature log: the compile loop folds the prefix up to
        // `visible_upto` when a body needs name resolution, so the snapshot
        // stays a two-usize record instead of a full map clone.
        sig_log.push((name, signature.clone()));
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

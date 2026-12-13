use super::*;

impl DeclParser {
    // The declarator state from `parse_top_level` is threaded through explicitly
    // so the parse order stays visible in one place.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn parse_file_scope_variables(
        &mut self,
        name: String,
        name_span: Range<usize>,
        return_type: C11Type,
        base_quals: Qualifiers,
        base_ret: C11Type,
        is_constexpr: bool,
        is_extern: bool,
        visible: &mut BTreeMap<String, Signature>,
        env: &mut C11TypeEnv,
    ) -> C11Result<Option<FunctionDecl>> {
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
                        TokenKind::Symbol(s) if matches!(s.as_str(), "{" | "(" | "[") => depth += 1,
                        TokenKind::Symbol(s) if matches!(s.as_str(), "}" | ")" | "]") => {
                            depth = depth.saturating_sub(1)
                        }
                        TokenKind::Symbol(s) if depth == 0 && matches!(s.as_str(), ";" | ",") => {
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
            // Review r2 stopgap R2-01 (decision 27): the VM materializes
            // file-scope variables at every function entry, so mutable globals
            // silently read stale per-function copies. Reject them outright;
            // const globals (and C23 constexpr objects) stay accepted.
            // `extern` declarations without an initializer are interface, not
            // storage (C11 6.9.2); virtual <name.h> stdlib headers rely on
            // them, so pure declarations stay accepted too.
            // A bare-name declarator whose type resolves to a function type
            // (function typedef, `FuncPtr` in this IR) with no initializer is
            // a tentative declaration of a function (C11 6.9.2), not data
            // storage: skip the gate and do not materialize a globals slot;
            // the later definition goes through the ordinary function path.
            let is_function_tentative_decl =
                init_tokens.is_none() && matches!(cur_ty, C11Type::FuncPtr { .. });
            let is_pure_declaration = is_extern && init_tokens.is_none();
            if !is_function_tentative_decl
                && !cur_quals.is_const
                && !is_constexpr
                && !is_pure_declaration
            {
                return Err(utiny_frontend_spi::unsupported_feature(
                    &self.file,
                    cur_span.clone(),
                    "mutable.global",
                    &format!(
                        "file-scope variable '{cur_name}' is mutable; only const globals are supported"
                    ),
                    "add `const` or make the variable function-local instead",
                ));
            }
            if is_function_tentative_decl {
                // The declaration itself still declares the name for the
                // rest of the translation unit (C11 6.9.2): register the
                // signature like a prototype would, without data storage.
                if let C11Type::FuncPtr {
                    params,
                    return_type: ret,
                } = &cur_ty
                {
                    visible.insert(
                        cur_name.clone(),
                        Signature {
                            name: cur_name.clone(),
                            params: params.clone(),
                            return_type: (**ret).clone(),
                            is_variadic: false,
                        },
                    );
                }
            }
            if !is_function_tentative_decl {
                self.globals.push(GlobalVarDecl {
                    name: cur_name,
                    ty: cur_ty,
                    quals: cur_quals,
                    init_tokens,
                    span: cur_span,
                });
            }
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
        Ok(None)
    }
}

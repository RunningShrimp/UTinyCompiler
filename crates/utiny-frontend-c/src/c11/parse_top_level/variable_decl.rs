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
        initial_quals: Qualifiers,
        base_ret: C11Type,
        is_constexpr: bool,
        is_extern: bool,
        is_static: bool,
        sig_log: &mut Vec<(String, Signature)>,
        unit_log: usize,
        env: &mut C11TypeEnv,
    ) -> C11Result<Option<FunctionDecl>> {
        let mut cur_name = name;
        let mut cur_span = name_span;
        let mut cur_ty = return_type;
        let mut cur_quals = initial_quals;
        let mut pending_fn_decl: Option<FunctionDecl> = None;
        // W9M-4b: the specifier's function-type bit, restored before every
        // declarator that reuses the shared base type.
        let base_fn_type = env.specifier_is_fn_type;
        let mut is_fn_type_decl = env.declarator_fn_type;
        loop {
            // GNU asm label after the declarator name (`register unsigned
            // long sp asm("rsp");`): see consume_asm_label_fn.
            self.consume_asm_label()?;
            // Support unsized `arr[] = { ... }` as well as `[N]` / `[M][N]`
            let unsized_elem = if matches!(
                (self.tokens.get(self.index), self.tokens.get(self.index + 1)),
                (
                    Some(Token { kind: TokenKind::Symbol(a), .. }),
                    Some(Token { kind: TokenKind::Symbol(b), .. })
                ) if a == "[" && b == "]"
            ) {
                self.index += 2;
                // `T name[][N]`: the inner dimensions belong to the element
                // type (W9-J4).
                Some(parse_array_suffixes(
                    cur_ty.clone(),
                    &self.tokens,
                    &mut self.index,
                    &self.file,
                    self.source_len,
                    env,
                )?)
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
            // GNU declaration attributes may also sit between the
            // declarator and the initializer
            // (`static initcall_t call __used __attribute__((__section__("x"))) = fn;`).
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
                cur_ty = self.complete_unsized_array(
                    &cur_name,
                    elem_ty,
                    init_tokens.as_deref(),
                    is_extern,
                    env,
                )?;
            }
            // W5-B (C11 6.7.7p17): a `typedef T name[]` definition with an
            // initializer completes with its own length; without one the
            // object stays incomplete unless `extern` (C11 6.9.2).
            if let C11Type::IncompleteArray(elem) = cur_ty.clone() {
                cur_ty = self.finish_incomplete_array_def(
                    elem,
                    init_tokens.as_deref(),
                    is_extern,
                    &cur_name,
                    cur_span.clone(),
                    env,
                )?;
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
            // `extern` declarations without an initializer are interface, not
            // storage (C11 6.9.2); virtual <name.h> stdlib headers rely on
            // them, so pure declarations stay accepted too.
            // A bare-name declarator whose type resolves to a function type
            // (function typedef, `FuncPtr` in this IR) with no initializer is
            // a tentative declaration of a function (C11 6.9.2), not data
            // storage: skip the gate and do not materialize a globals slot;
            // the later definition goes through the ordinary function path.
            // (R2-01 rework, 2026-12-13: mutable file-scope variables are
            // lowered to shared GlobalCell storage instead of rejected.)
            let is_function_tentative_decl = is_fn_type_decl
                && init_tokens.is_none()
                && matches!(cur_ty, C11Type::FuncPtr { .. });
            if is_function_tentative_decl {
                // Every declarator enters the signature log and fn_signatures
                // (a function-typedef list `static F a, b, c;` names all of
                // them); only the first feeds the single body-less
                // FunctionDecl returned by this call.
                if let Some(decl) = self.build_tentative_function(
                    &cur_name,
                    &cur_ty,
                    cur_span.clone(),
                    is_static,
                    unit_log,
                    sig_log.len() + 1,
                ) {
                    sig_log.push((cur_name.clone(), decl.signature.clone()));
                    env.fn_signatures.insert(cur_name.clone(), cur_ty.clone());
                    if pending_fn_decl.is_none() {
                        pending_fn_decl = Some(decl);
                    } else {
                        self.pending_decls.push(decl);
                    }
                }
            }
            let record_is_incomplete = match &cur_ty {
                C11Type::Struct(idx) => !env.structs[*idx].complete,
                C11Type::Union(idx) => !env.unions[*idx].complete,
                _ => false,
            };
            // N-01d (2026-12-18): every `extern` declaration without an
            // initializer is an interface declaration (C11 6.9.2), not
            // storage — complete scalar/pointer types included, not only
            // records whose body this TU never saw. Treating `extern int
            // gvar;` as a tentative definition made the emitted object
            // *define* a symbol another translation unit owns.
            let is_extern_interface_decl = init_tokens.is_none() && is_extern;
            // A tentative definition of a still-incomplete record
            // (`struct Foo x;` without an initializer and without `extern`)
            // only needs the record body by the END of the translation unit
            // (C11 6.9.2p3): a later body definition fills the same record
            // slot, so defer the storage-size check to end of TU (see
            // `incomplete_record_guard_fn`). An initializer needs the
            // storage size immediately (C11 6.7.9p3), so those keep the
            // inline error.
            if record_is_incomplete && !is_extern {
                if init_tokens.is_some() {
                    return Err(self.error_at(
                        cur_span,
                        "E-TYPE-INCOMPLETE",
                        "storage size of a record is not yet known (missing struct body)",
                        "type_check",
                    ));
                }
                match &cur_ty {
                    C11Type::Struct(idx) => {
                        self.defer_incomplete_record(false, *idx, cur_span.clone())
                    }
                    C11Type::Union(idx) => {
                        self.defer_incomplete_record(true, *idx, cur_span.clone())
                    }
                    _ => {}
                }
            }
            if !is_function_tentative_decl {
                // N-01f (2026-12-18): a same-name redeclaration denotes the
                // SAME object (C11 6.2.7): merge into one entry so a
                // trailing `extern` interface cannot shadow the definition
                // (kernel EXPORT_SYMBOL idiom) and cannot demote the storage
                // the definition owns; see `merge_global_redecl_fn` for the
                // per-rule C11 anchors.
                // W9M-3 (2026-12-19): an `extern` declaration of a record
                // that is still incomplete here (C11 6.7.2.3) is an
                // interface like any other — it used to get no globals slot
                // at all, so no function could bind the cell and
                // `&nop_mnt_idmap` reported `unknown local` (RP14:
                // fs.h:2485 in 490 TUs). The entry binds an address-only
                // global: referenced, never defined in this TU, while
                // `sizeof` and member access keep their incomplete-type
                // diagnostics.
                let unmark = init_tokens.is_some();
                let ty = super::merge_global_redecl_fn::merge_global_redecl(
                    &mut self.globals,
                    GlobalVarDecl {
                        name: cur_name.clone(),
                        ty: cur_ty.clone(),
                        quals: cur_quals,
                        init_tokens,
                        // N-01d (2026-12-18): an `extern` declaration
                        // without an initializer is an interface
                        // (C11 6.9.2), not storage.
                        is_extern_interface: is_extern_interface_decl,
                        // N-04 (2026-12-18): the source storage class —
                        // `static` keeps the definition local; non-static
                        // (tentative included) is external linkage.
                        is_static,
                        span: cur_span,
                    },
                );
                env.global_var_types.insert(cur_name.clone(), ty.clone());
                // W5-H2 (C11 6.2.7): a later definition restores a length.
                if unmark || matches!(&ty, C11Type::Array(_, l) if *l > 1) {
                    env.global_unsized_externs.remove(&cur_name);
                }
            }
            // GNU attributes may trail each declarator
            // (`extern int debug_locks __read_mostly;`); consume them
            // before the `,`/`;` that ends this declarator.
            while is_declaration_attribute_start(&self.tokens, self.index) {
                consume_declaration_attribute(
                    &self.tokens,
                    &mut self.index,
                    &self.file,
                    self.source_len,
                )?;
            }
            if !self.consume_sym(",") {
                break;
            }
            env.specifier_is_fn_type = base_fn_type;
            let (nt, nq, had_stars) = parse_pointer_stars_with_attrs(
                base_ret.clone(),
                base_quals,
                &self.tokens,
                &mut self.index,
                &self.file,
                self.source_len,
                env,
            )?;
            is_fn_type_decl = base_fn_type && !had_stars;
            let (nn, ns) = self.expect_ident()?;
            cur_ty = nt;
            cur_quals = nq;
            cur_name = nn;
            cur_span = ns;
        }
        self.expect_sym(";")?;
        Ok(pending_fn_decl)
    }
}

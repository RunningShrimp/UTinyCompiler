use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn compile_with_cache_bag_inner(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    mut facts: Option<&mut AnalysisFacts>,
    mut cache: Option<&mut dyn LexCache>,
    mut body_cache: Option<&mut dyn BodyCacheV2>,
    allow_multi_dir: bool,
    mode: GoStandardMode,
    limits: DiagnosticLimits,
) -> (Option<ProgramIrV2>, DiagnosticBag) {
    let mut bag = DiagnosticBag::new(limits);
    let mut recovery_steps = bag.limits().max_recovery_steps;
    let mut env = GoTypeEnv::new_with_mode(mode);
    let mut sorted_files: Vec<_> = files.iter().collect();
    sorted_files.sort_unstable_by(|a, b| a.logical_path.cmp(&b.logical_path));

    let mut inputs: Vec<ParsedFile<'_>> = Vec::with_capacity(sorted_files.len());
    for f in sorted_files {
        let Ok(source) = std::str::from_utf8(&f.bytes) else {
            bag.push_boxed(Diagnostic::project_config(
                "E-INPUT-UTF8",
                format!("source file is not valid UTF-8: {}", f.logical_path),
                "save the listed source file as UTF-8 and retry",
            ));
            continue;
        };
        let tokens = if let Some(c) = cache.as_mut() {
            if let Some(spans) = c.load(f) {
                restore_tokens(source, spans)
            } else {
                let had_err_before = bag.has_errors();
                let toks = tokenize_bag(source, &f.logical_path, &mut bag, &mut recovery_steps);
                if bag.has_errors() == had_err_before {
                    c.store(f, toks.iter().map(|t| (t.span.start, t.span.end)).collect());
                }
                toks
            }
        } else {
            tokenize_bag(source, &f.logical_path, &mut bag, &mut recovery_steps)
        };
        inputs.push(ParsedFile {
            file: &f.logical_path,
            bytes: &f.bytes,
            len: source.len(),
            tokens,
        });
    }

    let mut package: Option<(&Token<'_>, &str)> = None;
    let mut raw_types: Vec<RawTypeDecl<'_>> = Vec::new();
    let mut raw_consts: Vec<RawConstDecl<'_>> = Vec::new();
    let mut raw_vars: Vec<RawVarDecl<'_>> = Vec::new();
    let mut raw_funcs: Vec<RawFuncTokens<'_>> = Vec::new();
    let mut templates = GenericTemplates::default();

    for input in &inputs {
        let mut cursor = Cursor::new(&input.tokens, input.file, input.len);
        while cursor.peek().is_some_and(|t| t.text == ";") {
            cursor.tokens.next();
        }
        if cursor.peek().is_none() {
            continue;
        }
        if let Err(err) = cursor.expect("package") {
            bag.push_boxed(err);
            let cur_len = cursor.tokens.len();
            if !sync_go_top_level(&mut cursor, cur_len, &mut recovery_steps) {
                continue;
            }
        } else {
            match cursor.expect_identifier() {
                Ok(pkg_name) => {
                    if let Err(err) = cursor.expect(";") {
                        bag.push_boxed(err);
                    }
                    if let Some((prev, orig_file)) = package {
                        if !allow_multi_dir {
                            if let Err(err) = check_package(pkg_name, input.file, prev, orig_file) {
                                bag.push_boxed(err);
                            }
                        }
                    } else {
                        package = Some((pkg_name, input.file));
                    }
                }
                Err(err) => {
                    bag.push_boxed(err);
                    let cur_len = cursor.tokens.len();
                    if !sync_go_top_level(&mut cursor, cur_len, &mut recovery_steps) {
                        continue;
                    }
                }
            }
        }

        while let Some(tok) = cursor.peek() {
            if tok.text == ";" {
                cursor.tokens.next();
                continue;
            }
            let prev_len = cursor.tokens.len();
            let res: Go1Result<()> = match tok.text {
                "type" => parse_raw_type_decl(&mut cursor, &mut raw_types, &mut templates),
                "const" => parse_const_decl(&mut cursor, &mut raw_consts),
                "func" => capture_raw_func(&mut cursor, input.bytes).map(|rf| raw_funcs.push(rf)),
                "import" => {
                    let sp = tok.span.clone();
                    Err(utiny_frontend_spi::unsupported_feature(
                        input.file,
                        sp,
                        "go1.imports",
                        "package imports are outside explicit-manifest go1/0.2",
                        "list same-package source files explicitly in project.json",
                    ))
                }
                "var" if allow_multi_dir => parse_var_decl(&mut cursor, &mut raw_vars),
                "var" => {
                    let sp = tok.span.clone();
                    Err(utiny_frontend_spi::unsupported_feature(
                        input.file,
                        sp,
                        "go1.package_var",
                        "package-level var declarations require go1/0.3",
                        "declare variables inside functions in go1/0.2 or upgrade to go1/0.3",
                    ))
                }
                _ => Err(cursor.error(format!("unexpected top-level token {:?}", tok.text))),
            };
            if let Err(err) = res {
                bag.push_boxed(err);
                if !sync_go_top_level(&mut cursor, prev_len, &mut recovery_steps) {
                    break;
                }
            } else if cursor.tokens.len() >= prev_len {
                // Safety net: ensure strict monotonic consumption
                if cursor.tokens.next().is_none() {
                    break;
                }
            }
        }
    }

    // Resolve all package-level type declarations with recovery
    resolve_type_declarations_bag(&raw_types, &mut env, &mut bag);

    // Evaluate package-level constants with recovery
    let mut pkg_consts: BTreeMap<String, ConstDef> = BTreeMap::new();
    for raw in &raw_consts {
        if let Some(prev) = pkg_consts.get(raw.name.text) {
            let mut err = go1_error(
                raw.file,
                raw.name.span.clone(),
                "E-GO1-BIND",
                "bind",
                format!("duplicate constant {:?}", raw.name.text),
            );
            err.anchor = Some(format!("const:{}", raw.name.text));
            err.related.push(RelatedSpan::new(
                prev.file.clone(),
                prev.span.start,
                prev.span.end,
                "first declared here",
            ));
            bag.push_boxed(err);
            continue;
        }
        let annotated_ty = if let Some(ty_toks) = raw.ty_tokens {
            let end = ty_toks.last().map_or(raw.name.span.end, |t| t.span.end);
            let mut c = Cursor::new(ty_toks, raw.file, end);
            match c.expect_type(&mut env) {
                Ok(t) => Some(t),
                Err(err) => {
                    bag.push_boxed(err);
                    continue;
                }
            }
        } else {
            None
        };
        match body::eval_const_tokens(
            raw.file,
            raw.expr_tokens,
            annotated_ty,
            raw.iota,
            &pkg_consts,
            &mut env,
            raw.name.span.clone(),
        ) {
            Ok(evaluated) => {
                if let Some(facts) = facts.as_deref_mut() {
                    let ty_name = env.display_name(
                        evaluated
                            .ty
                            .as_ref()
                            .unwrap_or(&evaluated.value.default_go_type()),
                    );
                    facts.declare(
                        raw.name.text,
                        raw.file,
                        &raw.name.span,
                        EntityKind::ConstantV2(ty_name),
                    );
                }
                pkg_consts.insert(raw.name.text.to_owned(), evaluated);
            }
            Err(mut err) => {
                if err.anchor.is_none() {
                    err.anchor = Some(format!("const:{}", raw.name.text));
                }
                bag.push_boxed(err);
            }
        }
    }

    // Parse function and method signatures with recovery
    let mut definitions: BTreeMap<String, FunctionDecl<'_>> = BTreeMap::new();
    for raw in &raw_funcs {
        let end = raw.all_tokens.last().map_or(0, |t| t.span.end);
        let mut cursor = Cursor::new(raw.all_tokens, raw.file, end);
        match try_parse_generic_func_or_method(&mut cursor, &mut templates) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(err) => {
                bag.push_boxed(err);
                continue;
            }
        }
        let mut cursor = Cursor::new(raw.all_tokens, raw.file, end);
        match FunctionDecl::parse(&mut cursor, &mut env, &templates) {
            Ok(func) => {
                if let Some(prev) = definitions.get(&func.canonical_name) {
                    let mut err = func.duplicate(prev);
                    err.anchor = Some(format!("fn:{}", func.canonical_name));
                    bag.push_boxed(err);
                    continue;
                }
                if let Some(facts) = facts.as_deref_mut() {
                    let start = func.body[0].span.start;
                    let end = func.body.last().expect("body").span.end;
                    facts.declare(
                        &func.canonical_name,
                        raw.file,
                        &func.name.span,
                        EntityKind::FunctionV2 {
                            params: func
                                .params
                                .iter()
                                .map(|p| env.display_name(&p.ty))
                                .collect(),
                            results: func.results.iter().map(|t| env.display_name(t)).collect(),
                            definition_digest: Some(digest_bytes(&raw.file_bytes[start..end])),
                        },
                    );
                }
                definitions.insert(func.canonical_name.clone(), func);
            }
            Err(err) => {
                bag.push_boxed(err);
            }
        }
    }

    // Package-level vars with recovery
    for rv in &raw_vars {
        if rv.name.text == "_" {
            continue;
        }
        let var_ty = if let Some(ty_toks) = rv.ty_tokens {
            let end = ty_toks.last().map_or(rv.name.span.end, |t| t.span.end);
            let mut c = Cursor::new(ty_toks, rv.file, end);
            match c.expect_type(&mut env) {
                Ok(t) => t,
                Err(err) => {
                    bag.push_boxed(err);
                    GoType::Error
                }
            }
        } else if let Some(init_toks) = rv.init_tokens {
            match body::infer_pkg_var_type(
                rv.file,
                init_toks,
                &definitions,
                &pkg_consts,
                &templates,
                &mut env,
                rv.name.span.clone(),
            ) {
                Ok(t) => t,
                Err(err) => {
                    bag.push_boxed(err);
                    GoType::Error
                }
            }
        } else {
            bag.push_boxed(go1_error(
                rv.file,
                rv.name.span.clone(),
                "E-GO1-SYNTAX",
                "parse",
                "package-level var requires a type or initializer",
            ));
            GoType::Error
        };
        let getter_name = format!("__utiny_pkgvar_{}", rv.name.text);
        let init_slice = rv.init_tokens.unwrap_or(&[]);
        definitions.insert(
            getter_name.clone(),
            FunctionDecl {
                file: rv.file,
                canonical_name: getter_name,
                name: rv.name,
                receiver: None,
                params: Vec::new(),
                results: vec![var_ty],
                result_names: vec![None],
                body: init_slice,
                synth_init: Some(init_slice),
                variadic: false,
            },
        );
    }

    let mut functions: Vec<_> = definitions.values().collect();
    if let Some(idx) = functions.iter().position(|f| f.canonical_name == "main") {
        functions[..=idx].rotate_right(1);
    }
    let indices: BTreeMap<String, usize> = functions
        .iter()
        .enumerate()
        .map(|(i, f)| (f.canonical_name.clone(), i))
        .collect();
    env.base_fn_count = functions.len();

    for (idx, func) in functions.iter().enumerate() {
        if let Some(recv) = &func.receiver {
            let key = (recv.base_type_name.clone(), func.name.text.to_owned());
            if env.methods.contains_key(&key) {
                bag.push_boxed(go1_error(
                    func.file,
                    func.name.span.clone(),
                    "E-GO1-BIND",
                    "bind",
                    format!(
                        "duplicate method {:?} on type {}",
                        func.name.text, recv.base_type_name
                    ),
                ));
                continue;
            }
            let explicit_params: Vec<GoType> =
                func.params.iter().skip(1).map(|p| p.ty.clone()).collect();
            env.methods.insert(
                key,
                MethodSigInfo {
                    canonical_name: func.canonical_name.clone(),
                    is_ptr_recv: recv.is_pointer,
                    recv_ty: recv.ty.clone(),
                    params: explicit_params,
                    results: func.results.clone(),
                    fn_index: idx,
                    variadic: func.variadic,
                },
            );
        }
    }
    env.precompute_all_itables();

    if !bag.has_errors() {
        if let Some(cache) = body_cache.as_deref_mut() {
            let pkg = package.map_or("", |(n, _)| n.text);
            cache.prepare(&declaration_environment(pkg, &functions, &pkg_consts, &env));
        }
    }

    let mut lowered = Vec::new();
    for func in functions {
        let emit_this = require_entry && !bag.has_errors();
        if !bag.has_errors() {
            let has_closure_or_generics = func
                .body
                .iter()
                .any(|t| matches!(t.text, "func" | "defer" | "range"))
                || !templates.funcs.is_empty()
                || !templates.types.is_empty()
                || !templates.generic_methods.is_empty();
            if !has_closure_or_generics {
                if let Some(cache) = body_cache.as_deref_mut() {
                    let collect_facts = facts.is_some();
                    if let Some(cached) =
                        cache.load_body(func.file, &func.canonical_name, emit_this, collect_facts)
                    {
                        if cached_v2_valid_for_env(&cached, &env) {
                            if let Some(facts_ref) = facts.as_deref_mut() {
                                facts_ref.entities.extend(cached.facts.entities);
                                facts_ref.references.extend(cached.facts.references);
                            }
                            for w in cached.warnings {
                                bag.push(w);
                            }
                            if let Some(ir) = cached.ir {
                                lowered.push(ir);
                            }
                            continue;
                        }
                    }
                }
            }
        }
        let pre_diag_len = bag.len();
        let pre_err_count = bag.error_count();
        let pre_table_len = env.table.len();
        let pre_itables_len = env.itables.len();
        let pre_extra_fns = env.extra_functions.len();
        let pre_inst_types = env.instantiated_types.len();
        let pre_inst_funcs = env.instantiated_funcs.len();
        let collect_facts = facts.is_some();
        let mut local_facts = AnalysisFacts::default();
        let ir = body::lower_function_bag(
            func,
            &definitions,
            &indices,
            &pkg_consts,
            &templates,
            &mut env,
            emit_this,
            collect_facts.then_some(&mut local_facts),
            &mut bag,
            &mut recovery_steps,
        );
        if bag.error_count() == pre_err_count && !bag.has_errors() {
            let body_warnings: Vec<Diagnostic> = bag.items()[pre_diag_len..]
                .iter()
                .filter(|d| d.is_warning())
                .cloned()
                .collect();
            let has_closure_or_generics = func.body.iter().any(|t| t.text == "func")
                || !templates.funcs.is_empty()
                || !templates.types.is_empty();
            let pure_body = !has_closure_or_generics
                && env.table.len() == pre_table_len
                && env.itables.len() == pre_itables_len
                && env.extra_functions.len() == pre_extra_fns
                && env.instantiated_types.len() == pre_inst_types
                && env.instantiated_funcs.len() == pre_inst_funcs;
            if pure_body {
                if let Some(cache) = body_cache.as_deref_mut() {
                    cache.store_body(
                        func.file,
                        &func.canonical_name,
                        emit_this,
                        collect_facts,
                        CachedBodyV2 {
                            ir: ir.clone(),
                            facts: local_facts.clone(),
                            warnings: body_warnings,
                        },
                    );
                }
            }
            if let Some(ir_fn) = ir {
                lowered.push(ir_fn);
            }
        }
        if let Some(facts_ref) = facts.as_deref_mut() {
            facts_ref.entities.extend(local_facts.entities);
            facts_ref.references.extend(local_facts.references);
        }
    }

    if bag.has_errors() {
        return (None, bag);
    }
    if require_entry {
        lowered.extend(env.extra_functions);
    }
    if !require_entry {
        return (None, bag);
    }
    if let Err(err) = require_main(package, definitions.get("main")) {
        bag.push_boxed(err);
        return (None, bag);
    }
    let type_table_digest = env.table.digest();
    let aggregate_layout_digest = env.table.aggregate_layout_digest();
    (
        Some(ProgramIrV2 {
            target: target.to_owned(),
            snapshot_id: snapshot_id.to_owned(),
            data_model_version: DATA_MODEL_VERSION.to_owned(),
            type_rules_version: TYPE_RULES_VERSION.to_owned(),
            numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
            type_table_digest,
            aggregate_layout_digest,
            type_table: env.table,
            functions: lowered,
            itables: env.itables,
            extern_imports: Vec::new(),
        }),
        bag,
    )
}

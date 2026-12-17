use super::*;

mod bodies;
mod declarations;
mod tokenize;
mod top_level;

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
    produce_program: bool,
) -> (Option<ProgramIrV2>, DiagnosticBag) {
    let mut bag = DiagnosticBag::new(limits);
    let mut recovery_steps = bag.limits().max_recovery_steps;
    let mut env = GoTypeEnv::new_with_mode(mode);
    let mut sorted_files: Vec<_> = files.iter().collect();
    sorted_files.sort_unstable_by(|a, b| a.logical_path.cmp(&b.logical_path));

    let inputs =
        tokenize::tokenize_inputs(&sorted_files, cache.take(), &mut bag, &mut recovery_steps);

    let mut decls = top_level::scan_inputs(&inputs, allow_multi_dir, &mut bag, &mut recovery_steps);
    let package = decls.package;

    // Resolve all package-level type declarations with recovery
    resolve_type_declarations_bag(&decls.raw_types, &mut env, &mut bag);

    // Evaluate package-level constants with recovery
    let pkg_consts =
        declarations::eval_package_consts(&decls.raw_consts, &mut env, &mut facts, &mut bag);

    // Parse function and method signatures with recovery
    let mut definitions = declarations::parse_function_declarations(
        &decls.raw_funcs,
        &mut env,
        &mut decls.templates,
        &mut facts,
        &mut bag,
    );

    // Package-level vars with recovery
    declarations::synthesize_pkg_var_getters(
        &decls.raw_vars,
        &mut definitions,
        &pkg_consts,
        &decls.templates,
        &mut env,
        &mut bag,
    );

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

    let mut lowered = bodies::lower_bodies(
        &functions,
        &definitions,
        &indices,
        &pkg_consts,
        &decls.templates,
        &mut env,
        require_entry,
        produce_program,
        &mut facts,
        &mut body_cache,
        &mut bag,
        &mut recovery_steps,
    );

    if bag.has_errors() {
        return (None, bag);
    }
    if require_entry || produce_program {
        lowered.extend(env.extra_functions);
    }
    if !require_entry && !produce_program {
        return (None, bag);
    }
    if require_entry {
        if let Err(err) = require_main(package, definitions.get("main")) {
            bag.push_boxed(err);
            return (None, bag);
        }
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
            exports: Default::default(),
            lazy_functions: BTreeMap::new(),
            asm_units: Vec::new(),
        }),
        bag,
    )
}

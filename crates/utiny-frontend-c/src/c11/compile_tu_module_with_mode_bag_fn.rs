use super::variadic_guard_fn::reject_variadic_definitions;
use super::*;

mod extern_imports;
mod extern_thunks;

use extern_imports::append_block_extern_imports;
use extern_imports::collect_extern_imports;
use extern_thunks::build_extern_thunks;

#[allow(clippy::too_many_arguments)]
pub fn compile_tu_module_with_mode_bag(
    module_id: &str,
    units: &[(String, String)],
    target: &str,
    snapshot_id: &str,
    mut facts: Option<&mut AnalysisFacts>,
    limits: DiagnosticLimits,
    mode: CStandardMode,
    language_profile: &str,
    stdlib: bool,
) -> (Option<ModuleIrV2>, DiagnosticBag) {
    let mut bag = DiagnosticBag::new(limits);
    let mut recovery_steps = bag.limits().max_recovery_steps;
    let mut env = C11TypeEnv::new_with_mode(mode, stdlib);
    let mut all_signatures: BTreeMap<String, Signature> = BTreeMap::new();
    let mut declaration_spans: BTreeMap<String, SourceSpan> = BTreeMap::new();
    let mut defined_names: BTreeSet<String> = BTreeSet::new();
    let mut declarations: Vec<FunctionDecl> = Vec::new();
    let mut all_globals: Vec<GlobalVarDecl> = Vec::new();
    // Per-unit append-only signature logs: each parsed declaration records
    // signature map, keeping name-resolution state linear in TU size.
    let mut sig_logs: Vec<Vec<(String, Signature)>> = Vec::new();
    for (file_path, source) in units {
        let tokens = tokenize_bag_with_mode(source, file_path, mode, &mut bag, &mut recovery_steps);
        let unit_log = sig_logs.len();
        let mut sig_log: Vec<(String, Signature)> = Vec::new();
        let mut parser = DeclParser::new(tokens, file_path, source.len());
        while !parser.at_end() {
            if parser.consume_sym(";") {
                continue;
            }
            let prev_idx = parser.index;
            if parser.peek_kw("typedef") {
                if let Err(err) = parser.parse_typedef(&mut env) {
                    bag.push_boxed(err);
                    if !sync_c11_top_level(&mut parser, prev_idx, &mut recovery_steps) {
                        break;
                    }
                }
                continue;
            }
            match parser.parse_top_level(&mut sig_log, unit_log, &mut env) {
                Ok(Some(decl)) => {
                    if let Some(prev) = all_signatures.get(&decl.signature.name) {
                        if !signatures_compatible(prev, &decl.signature, &env) {
                            let prev_span = &declaration_spans[&decl.signature.name];
                            let mut err = c11_error(
                                &decl.file,
                                decl.span.clone(),
                                "E-C11-CONFLICT",
                                "bind",
                                format!("conflicting declaration for {}", decl.signature.name),
                            );
                            err.anchor = Some(format!("fn:{}", decl.signature.name));
                            err.related.push(RelatedSpan::new(
                                prev_span.file.clone(),
                                prev_span.start,
                                prev_span.end,
                                "previous declaration here",
                            ));
                            bag.push_boxed(err);
                            continue;
                        }
                    } else {
                        all_signatures.insert(decl.signature.name.clone(), decl.signature.clone());
                        declaration_spans.insert(
                            decl.signature.name.clone(),
                            SourceSpan {
                                file: decl.file.clone(),
                                start: decl.span.start,
                                end: decl.span.end,
                            },
                        );
                    }
                    if decl.body.is_some() && !defined_names.insert(decl.signature.name.clone()) {
                        let mut err = c11_error(
                            &decl.file,
                            decl.span.clone(),
                            "E-C11-DUPLICATE-DEFINITION",
                            "bind",
                            format!("duplicate definition of {}", decl.signature.name),
                        );
                        err.anchor = Some(format!("fn:{}", decl.signature.name));
                        bag.push_boxed(err);
                        continue;
                    }
                    if let Some(facts_ref) = facts.as_deref_mut() {
                        facts_ref.declare(
                            &decl.signature.name,
                            &decl.file,
                            &decl.span,
                            EntityKind::FunctionV2 {
                                params: decl
                                    .signature
                                    .params
                                    .iter()
                                    .map(|t| env.display_name(t))
                                    .collect(),
                                results: if decl.signature.return_type == C11Type::Void {
                                    Vec::new()
                                } else {
                                    vec![env.display_name(&decl.signature.return_type)]
                                },
                                definition_digest: decl
                                    .body_span
                                    .as_ref()
                                    .and_then(|r| source.as_bytes().get(r.clone()))
                                    .map(digest_bytes),
                            },
                        );
                    }
                    declarations.push(decl);
                }
                Ok(None) => {
                    if parser.index <= prev_idx {
                        parser.index = (prev_idx + 1).min(parser.tokens.len());
                    }
                }
                Err(err) => {
                    bag.push_boxed(err);
                    if !sync_c11_top_level(&mut parser, prev_idx, &mut recovery_steps) {
                        break;
                    }
                }
            }
        }
        // End of this translation unit: tentative definitions of
        // still-incomplete records fail here, at their declaration span
        // (C11 6.9.2p3, see `incomplete_record_guard_fn`).
        for err in parser.flush_deferred_incomplete_records(&env) {
            bag.push(err);
        }
        all_globals.extend(parser.globals);
        sig_logs.push(sig_log);
    }

    let mut definitions: Vec<_> = declarations
        .into_iter()
        .filter(|d| d.body.is_some())
        .collect();
    definitions.sort_unstable_by(|a, b| a.signature.name.cmp(&b.signature.name));

    reject_variadic_definitions(&definitions, &mut bag);
    if bag.has_errors() {
        return (None, bag);
    }
    let mut function_indices = BTreeMap::new();
    for (idx, def) in definitions.iter().enumerate() {
        function_indices.insert(def.signature.name.clone(), idx);
    }

    let (mut candidate_imports, extern_map) = collect_extern_imports(
        &all_signatures,
        &function_indices,
        &declaration_spans,
        &mut env,
    );
    let (extern_thunks, thunk_functions) =
        build_extern_thunks(&extern_map, &candidate_imports, &definitions, &all_globals);

    let file_sources: BTreeMap<String, String> =
        units.iter().map(|(p, s)| (p.clone(), s.clone())).collect();
    let symbols = body::Symbols {
        indices: &function_indices,
        signatures: &all_signatures,
        spans: &declaration_spans,
        extern_imports: Some(&extern_map),
        extern_thunks: Some(&extern_thunks),
        globals: &all_globals,
        sources: &file_sources,
    };

    let mut functions = Vec::with_capacity(definitions.len() + thunk_functions.len());
    for def in &definitions {
        if let Some(func) = body::lower_bag(
            def,
            &sig_logs,
            &symbols,
            &mut env,
            !bag.has_errors(),
            facts.as_deref_mut(),
            &mut bag,
            &mut recovery_steps,
        ) {
            functions.push(func);
        }
    }

    if bag.has_errors() {
        return (None, bag);
    }
    // K-14: resolve block-extern `CallExtern` placeholders (C11 6.2.2p5).
    append_block_extern_imports(&mut candidate_imports, &mut env);
    functions.extend(thunk_functions);
    // Synthetic module init function (R2-01/R2-02 rework): runs every
    // file-scope initializer exactly once before the entry function. Pushed
    // BEFORE used_imp_indices collection and the CallExtern remap so its own
    // extern references (function addresses in initializers) participate in
    // the same remapping as every other function. The linker turns
    // module.init_functions into CallDirect instructions at the head of the
    // linked entry function; exports are enumerated before this push, so
    // their indices are unaffected.
    let mut init_functions = Vec::new();
    if !bag.has_errors() {
        let init_file = file_sources.keys().next().cloned().unwrap_or_default();
        match body::build_global_init_function(
            &symbols,
            &mut env,
            &init_file,
            Some(&mut bag),
            recovery_steps,
        ) {
            Ok((Some(f), _)) => {
                functions.push(f);
                init_functions.push(functions.len() - 1);
            }
            Ok((None, _)) => {}
            Err(err) => bag.push_boxed(err),
        }
        if bag.has_errors() {
            return (None, bag);
        }
    }
    let mut used_imp_indices = BTreeSet::new();
    for f in &functions {
        for b in &f.blocks {
            for inst in &b.instructions {
                if let InstructionV2::CallExtern { import_idx } = *inst {
                    used_imp_indices.insert(import_idx);
                }
            }
        }
    }
    let mut imp_remap: BTreeMap<usize, usize> = BTreeMap::new();
    let mut imports = Vec::new();
    for old_idx in used_imp_indices {
        let new_idx = imports.len();
        imp_remap.insert(old_idx, new_idx);
        imports.push(candidate_imports[old_idx].clone());
    }
    for f in &mut functions {
        for b in &mut f.blocks {
            for inst in &mut b.instructions {
                if let InstructionV2::CallExtern { import_idx } = inst {
                    *import_idx = imp_remap[import_idx];
                }
            }
        }
    }

    let mut exports = Vec::with_capacity(definitions.len());
    for (idx, def) in definitions.iter().enumerate() {
        let f = &functions[idx];
        exports.push(ExportFunc {
            symbol: def.signature.name.clone(),
            local_fn_idx: idx,
            params: f.params.clone(),
            results: f.results.clone(),
            is_public: !def.is_static,
            is_hidden: false,
            source: Some(SourceSpan {
                file: def.file.clone(),
                start: def.span.start,
                end: def.span.end,
            }),
        });
    }

    let mut module = ModuleIrV2 {
        module_id: module_id.to_owned(),
        language_profile: language_profile.to_owned(),
        target: target.to_owned(),
        snapshot_id: snapshot_id.to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: env.table,
        exports,
        imports,
        functions,
        init_functions,
        itables: Vec::new(),
        data_exports: GlobalVarDecl::external_linkage_names(&all_globals),
        asm_units: Vec::new(),
    };
    module.interface_digest = module.compute_interface_digest();
    (Some(module), bag)
}

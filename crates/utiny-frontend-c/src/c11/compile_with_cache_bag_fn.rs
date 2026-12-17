use super::variadic_guard_fn::reject_variadic_definitions;
use super::*;

#[allow(clippy::too_many_arguments)]
pub fn compile_with_cache_bag(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    mut facts: Option<&mut AnalysisFacts>,
    mut cache: Option<&mut dyn LexCache>,
    mut body_cache: Option<&mut dyn BodyCacheV2>,
    limits: DiagnosticLimits,
) -> (Option<ProgramIrV2>, DiagnosticBag) {
    let mut bag = DiagnosticBag::new(limits);
    let mut recovery_steps = bag.limits().max_recovery_steps;
    let mut env = C11TypeEnv::new();
    let mut declarations = Vec::new();
    let mut all_signatures: BTreeMap<String, Signature> = BTreeMap::new();
    let mut declaration_spans: BTreeMap<String, SourceSpan> = BTreeMap::new();
    let mut globals: Vec<GlobalVarDecl> = Vec::new();
    // Per-unit append-only signature logs (see compile_tu_module_with_mode_bag):
    // declarations record `(unit_log, visible_upto)` instead of a map clone.
    let mut sig_logs: Vec<Vec<(String, Signature)>> = Vec::new();

    for file in files {
        let Ok(source) = std::str::from_utf8(&file.bytes) else {
            bag.push_boxed(Diagnostic::project_config(
                "E-INPUT-UTF8",
                format!("source file is not valid UTF-8: {}", file.logical_path),
                "save the listed source file as UTF-8 and retry",
            ));
            continue;
        };
        let tokens = if let Some(c) = cache.as_mut() {
            if c.load(file).is_some() {
                match cached_tokens(source, file, *c) {
                    Ok(t) => t,
                    Err(_) => {
                        tokenize_bag(source, &file.logical_path, &mut bag, &mut recovery_steps)
                    }
                }
            } else {
                let before = bag.len();
                let toks = tokenize_bag(source, &file.logical_path, &mut bag, &mut recovery_steps);
                if bag.len() == before {
                    c.store(
                        file,
                        toks.iter().map(|t| (t.span.start, t.span.end)).collect(),
                    );
                }
                toks
            }
        } else {
            tokenize_bag(source, &file.logical_path, &mut bag, &mut recovery_steps)
        };
        let mut parser = DeclParser::new(tokens, &file.logical_path, source.len());
        let unit_log = sig_logs.len();
        let mut sig_log: Vec<(String, Signature)> = Vec::new();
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
                            let mut diag = parser.error_at(
                                decl.span.clone(),
                                "E-C11-SIGNATURE",
                                "conflicting C11 function declarations",
                                "type_check",
                            );
                            diag.anchor = Some(format!("fn:{}", decl.signature.name));
                            if let Some(prev_span) = declaration_spans.get(&decl.signature.name) {
                                diag.related.push(RelatedSpan::new(
                                    prev_span.file.clone(),
                                    prev_span.start,
                                    prev_span.end,
                                    "previous declaration",
                                ));
                            }
                            bag.push_boxed(diag);
                            continue;
                        }
                    }
                    if decl.body.is_some()
                        && declarations.iter().any(|item: &FunctionDecl| {
                            item.signature.name == decl.signature.name && item.body.is_some()
                        })
                    {
                        let mut diag = parser.error_at(
                            decl.span.clone(),
                            "E-C11-DUPLICATE-DEFINITION",
                            "function has more than one definition",
                            "type_check",
                        );
                        diag.anchor = Some(format!("fn:{}", decl.signature.name));
                        bag.push_boxed(diag);
                        continue;
                    }
                    all_signatures.insert(decl.signature.name.clone(), decl.signature.clone());
                    declaration_spans.insert(
                        decl.signature.name.clone(),
                        SourceSpan {
                            file: decl.file.clone(),
                            start: decl.span.start,
                            end: decl.span.end,
                        },
                    );
                    if let Some(facts) = facts.as_deref_mut() {
                        facts.declare(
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
                                    .and_then(|r| file.bytes.get(r.clone()))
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
        globals.extend(parser.globals);
        sig_logs.push(sig_log);
    }

    let mut definitions: Vec<_> = declarations
        .into_iter()
        .filter(|d| d.body.is_some())
        .collect();
    definitions.sort_unstable_by(|a, b| {
        (a.signature.name != "main", a.signature.name.as_str())
            .cmp(&(b.signature.name != "main", b.signature.name.as_str()))
    });
    reject_variadic_definitions(&definitions, &mut bag);
    if bag.has_errors() {
        return (None, bag);
    }
    if require_entry
        && !bag.has_errors()
        && !definitions.first().is_some_and(FunctionDecl::is_entry)
    {
        bag.push_boxed(Diagnostic::project_config(
            "E-C11-ENTRY",
            "executable C11 target requires int main(void)",
            "define int main(void) before building an executable",
        ));
    }

    let mut function_indices = BTreeMap::new();
    for (idx, def) in definitions.iter().enumerate() {
        function_indices.insert(def.signature.name.clone(), idx);
    }
    let mut file_sources: BTreeMap<String, String> = BTreeMap::new();
    for file in files {
        if let Ok(s) = std::str::from_utf8(&file.bytes) {
            file_sources.insert(file.logical_path.clone(), s.to_owned());
        }
    }
    let symbols = body::Symbols {
        indices: &function_indices,
        signatures: &all_signatures,
        spans: &declaration_spans,
        extern_imports: None,
        extern_thunks: None,
        globals: &globals,
        sources: &file_sources,
    };
    if !bag.has_errors() {
        if let Some(cache) = body_cache.as_deref_mut() {
            cache.prepare(&declaration_environment(&symbols, &definitions, &env));
        }
    }

    let mut functions = Vec::new();
    for def in &definitions {
        let emit_this = require_entry && !bag.has_errors();
        if !bag.has_errors() {
            if let Some(cache) = body_cache.as_deref_mut() {
                if let Ok(cached_fn) =
                    try_load_cached_c11(def, &env, emit_this, facts.as_deref_mut(), cache, &mut bag)
                {
                    if let Some(f) = cached_fn {
                        functions.push(f);
                    }
                    continue;
                }
            }
        }
        let pre_diag_len = bag.len();
        let pre_errors = bag.error_count();
        let collect_facts = facts.is_some();
        let mut local_facts = AnalysisFacts::default();
        let lowered = body::lower_bag(
            def,
            &sig_logs,
            &symbols,
            &mut env,
            emit_this,
            collect_facts.then_some(&mut local_facts),
            &mut bag,
            &mut recovery_steps,
        );
        if bag.error_count() == pre_errors && !bag.has_errors() {
            let body_warnings: Vec<Diagnostic> = bag.items()[pre_diag_len..]
                .iter()
                .filter(|d| d.is_warning())
                .cloned()
                .collect();
            if let Some(cache) = body_cache.as_deref_mut() {
                cache.store_body(
                    &def.file,
                    &def.signature.name,
                    emit_this,
                    collect_facts,
                    CachedBodyV2 {
                        ir: lowered.clone(),
                        facts: local_facts.clone(),
                        warnings: body_warnings,
                    },
                );
            }
            if let Some(func) = lowered {
                functions.push(func);
            }
        }
        if let Some(facts_ref) = facts.as_deref_mut() {
            facts_ref.entities.extend(local_facts.entities);
            facts_ref.references.extend(local_facts.references);
        }
    }

    if bag.has_errors() || !require_entry {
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
            functions,
            itables: Vec::new(),
            extern_imports: Vec::new(),
            exports: Default::default(),
            lazy_functions: BTreeMap::new(),
            asm_units: Vec::new(),
        }),
        bag,
    )
}

use super::*;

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
) -> (Option<ModuleIrV2>, DiagnosticBag) {
    let mut bag = DiagnosticBag::new(limits);
    let mut recovery_steps = bag.limits().max_recovery_steps;
    let mut env = C11TypeEnv::new_with_mode(mode);
    let mut all_signatures: BTreeMap<String, Signature> = BTreeMap::new();
    let mut declaration_spans: BTreeMap<String, SourceSpan> = BTreeMap::new();
    let mut defined_names: BTreeSet<String> = BTreeSet::new();
    let mut declarations: Vec<FunctionDecl> = Vec::new();
    let mut all_globals: Vec<GlobalVarDecl> = Vec::new();

    for (file_path, source) in units {
        let tokens = tokenize_bag_with_mode(source, file_path, mode, &mut bag, &mut recovery_steps);
        let mut visible: BTreeMap<String, Signature> = BTreeMap::new();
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
            match parser.parse_top_level(&mut visible, &mut env) {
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
        all_globals.extend(parser.globals);
    }

    let mut definitions: Vec<_> = declarations
        .into_iter()
        .filter(|d| d.body.is_some())
        .collect();
    definitions.sort_unstable_by(|a, b| a.signature.name.cmp(&b.signature.name));

    let mut function_indices = BTreeMap::new();
    for (idx, def) in definitions.iter().enumerate() {
        function_indices.insert(def.signature.name.clone(), idx);
    }

    let mut candidate_imports: Vec<ImportFunc> = Vec::new();
    let mut extern_map: BTreeMap<String, usize> = BTreeMap::new();
    for (name, sig) in &all_signatures {
        if function_indices.contains_key(name) {
            continue;
        }
        let params: Vec<_> = sig.params.iter().map(|t| env.intern_ir(t)).collect();
        let results = if sig.return_type == C11Type::Void {
            Vec::new()
        } else {
            vec![env.intern_ir(&sig.return_type)]
        };
        let idx = candidate_imports.len();
        extern_map.insert(name.clone(), idx);
        candidate_imports.push(ImportFunc {
            symbol: name.clone(),
            params,
            results,
            source: declaration_spans[name].clone(),
        });
    }

    let mut addr_taken_externs: BTreeSet<String> = BTreeSet::new();
    let mut scan_for_fptr = |toks: &[Token]| {
        for (ti, tok) in toks.iter().enumerate() {
            if let TokenKind::Ident(n) = &tok.kind {
                if extern_map.contains_key(n) {
                    let is_direct_call = matches!(
                        toks.get(ti + 1),
                        Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "("
                    );
                    if !is_direct_call {
                        addr_taken_externs.insert(n.clone());
                    }
                }
            }
        }
    };
    for def in &definitions {
        if let Some(btoks) = &def.body {
            scan_for_fptr(btoks);
        }
    }
    for gv in &all_globals {
        if let Some(itoks) = &gv.init_tokens {
            scan_for_fptr(itoks);
        }
    }
    let mut extern_thunks: BTreeMap<String, usize> = BTreeMap::new();
    let mut thunk_functions: Vec<FunctionIrV2> = Vec::new();
    for sym in addr_taken_externs {
        let imp_idx = extern_map[&sym];
        let imp = &candidate_imports[imp_idx];
        let fn_idx = definitions.len() + thunk_functions.len();
        extern_thunks.insert(sym.clone(), fn_idx);
        let mut insts = Vec::with_capacity(imp.params.len() + 1);
        for p in 0..imp.params.len() {
            insts.push(InstructionV2::LoadLocal(p));
        }
        insts.push(InstructionV2::CallExtern {
            import_idx: imp_idx,
        });
        thunk_functions.push(FunctionIrV2 {
            name: format!("__utiny_thunk_{sym}"),
            params: imp.params.clone(),
            results: imp.results.clone(),
            entry: 0,
            blocks: vec![utiny_ir::v2::inst::BlockIrV2 {
                instructions: insts,
                terminator: utiny_ir::v2::inst::TerminatorV2::Return {
                    count: imp.results.len(),
                },
            }],
        });
    }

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
        let emit_this = !bag.has_errors();
        if let Some(func) = body::lower_bag(
            def,
            &symbols,
            &mut env,
            emit_this,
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

    functions.extend(thunk_functions);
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
        init_functions: Vec::new(),
        itables: Vec::new(),
    };
    module.interface_digest = module.compute_interface_digest();
    (Some(module), bag)
}

use super::*;

pub fn compile_module(ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
    let mut bag = DiagnosticBag::new(ctx.limits);
    let mut sorted_files = ctx.module.files.clone();
    sorted_files.sort();

    let mut sources: BTreeMap<String, &str> = BTreeMap::new();
    let mut file_digests: Vec<String> = Vec::with_capacity(sorted_files.len());
    let mut digest_buf = Vec::new();
    digest_buf.extend_from_slice(b"utiny.minilang.v01.unit.key.v1\0");
    digest_buf.extend_from_slice(ctx.module.module_id.as_bytes());
    digest_buf.push(0);

    for fpath in &sorted_files {
        let Some(cf) = ctx
            .workspace
            .snapshot
            .files
            .iter()
            .find(|f| f.logical_path == *fpath)
        else {
            bag.push_boxed(Diagnostic::project_config(
                "E-PROJECT-MISSING-FILE",
                format!("module file missing from workspace snapshot: {fpath}"),
                "ensure all module files are captured in workspace snapshot",
            ));
            continue;
        };
        let Ok(src) = std::str::from_utf8(&cf.bytes) else {
            bag.push_boxed(Diagnostic::project_config(
                "E-INPUT-UTF8",
                format!("source file is not valid UTF-8: {fpath}"),
                "save source files as UTF-8",
            ));
            continue;
        };
        sources.insert(fpath.clone(), src);
        digest_buf.extend_from_slice(b"file:");
        digest_buf.extend_from_slice(fpath.as_bytes());
        digest_buf.push(b'=');
        digest_buf.extend_from_slice(cf.digest.as_bytes());
        digest_buf.push(b'\n');
        file_digests.push(cf.digest.clone());
    }

    let source_digest = if file_digests.len() == 1 {
        file_digests.remove(0)
    } else {
        digest_bytes(&digest_buf)
    };

    if bag.has_errors() {
        return FrontendUnitOutput {
            module_id: ctx.module.module_id.clone(),
            source_digest,
            interface_digest: String::new(),
            module_ir: None,
            facts: AnalysisFacts::default(),
            diagnostics: bag,
        };
    }

    // Pass 1: Parse every file in this module with multi-error recovery
    let mut parsed_files: Vec<FileAst> = Vec::with_capacity(sorted_files.len());
    for fpath in &sorted_files {
        if let Some(&src) = sources.get(fpath.as_str()) {
            parsed_files.push(parse_file(fpath, src, &mut bag));
        }
    }

    let mut env = ModuleEnv {
        module_id: ctx.module.module_id.clone(),
        sources,
        table: TypeTable::new_v2(),
        structs: Vec::new(),
        local_struct_by_name: BTreeMap::new(),
        imported_struct_by_key: BTreeMap::new(),
        private_imported_structs: BTreeSet::new(),
        local_fns: Vec::new(),
        local_fn_by_name: BTreeMap::new(),
        imported_modules: BTreeSet::new(),
        imported_fns: BTreeMap::new(),
        imports_ir: Vec::new(),
        import_idx_by_sym: BTreeMap::new(),
        facts: AnalysisFacts::default(),
        collect_facts: ctx.collect_facts,
        bag,
    };

    // Pass 2: Validate imports & populate imported symbols/structs from `ctx.dep_exports`
    let known_ws_mods: BTreeSet<&str> = ctx
        .workspace
        .modules
        .iter()
        .map(|m| m.module_id.as_str())
        .collect();
    for ast in &parsed_files {
        for imp in &ast.imports {
            if !known_ws_mods.contains(imp.module_name.as_str()) {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-MINILANG-IMPORT",
                    "import",
                    format!(
                        "imported module `{}` not found in workspace",
                        imp.module_name
                    ),
                    SourceSpan {
                        file: ast.file.clone(),
                        start: imp.name_span.start,
                        end: imp.name_span.end,
                    },
                    "add the module to the workspace manifest or check the module name",
                );
                diag.anchor = Some(format!("mod:{}/import:{}", env.module_id, imp.module_name));
                env.push_diag(*diag);
                continue;
            }
            if env.imported_modules.insert(imp.module_name.clone()) {
                if let Some(dep_vmod) = ctx.dep_exports.get(&imp.module_name) {
                    env.import_dep_module(&imp.module_name, dep_vmod);
                }
            }
        }
    }

    // Pass 3: Collect and layout local structs (with cycle detection)
    let mut local_struct_decls: Vec<(String, StructDecl)> = Vec::new();
    let mut local_fn_decls: Vec<(String, FnDecl)> = Vec::new();
    for ast in &parsed_files {
        for item in &ast.items {
            match item {
                Item::Struct(sd) => {
                    if env.local_struct_by_name.contains_key(&sd.name) {
                        let mut diag = Diagnostic::user_source_with_span(
                            "E-MINILANG-BIND",
                            "bind",
                            format!("duplicate struct declaration `{}`", sd.name),
                            SourceSpan {
                                file: ast.file.clone(),
                                start: sd.name_span.start,
                                end: sd.name_span.end,
                            },
                            "rename or remove the duplicate struct declaration",
                        );
                        diag.anchor = Some(format!("struct:{}:dup", sd.name));
                        env.push_diag(*diag);
                        continue;
                    }
                    let sidx = env.structs.len();
                    env.structs.push(StructInfo {
                        display_name: sd.name.clone(),
                        fields: Vec::new(),
                        ir_id: None,
                    });
                    env.local_struct_by_name.insert(sd.name.clone(), sidx);
                    local_struct_decls.push((ast.file.clone(), sd.clone()));
                }
                Item::Function(fd) => {
                    local_fn_decls.push((ast.file.clone(), fd.clone()));
                }
            }
        }
    }

    let mut struct_state: BTreeMap<usize, u8> = BTreeMap::new();
    let decl_by_sidx: BTreeMap<usize, (String, StructDecl)> = local_struct_decls
        .into_iter()
        .map(|(f, sd)| (env.local_struct_by_name[&sd.name], (f, sd)))
        .collect();
    let sidx_list: Vec<usize> = decl_by_sidx.keys().copied().collect();
    for sidx in sidx_list {
        resolve_local_struct(&mut env, sidx, &decl_by_sidx, &mut struct_state);
    }

    // Pass 4: Register all local function signatures
    let mut accepted_fns: Vec<(usize, String, FnDecl)> = Vec::new();
    for (file, fd) in local_fn_decls {
        if env.local_fn_by_name.contains_key(&fd.name) {
            let mut diag = Diagnostic::user_source_with_span(
                "E-MINILANG-BIND",
                "bind",
                format!("duplicate function declaration `{}`", fd.name),
                SourceSpan {
                    file: file.clone(),
                    start: fd.name_span.start,
                    end: fd.name_span.end,
                },
                "rename or remove the duplicate function definition",
            );
            diag.anchor = Some(format!("fn:{}:dup", fd.name));
            env.push_diag(*diag);
            continue;
        }
        let mut seen_params = BTreeSet::new();
        let mut param_names = Vec::with_capacity(fd.params.len());
        let mut param_spans = Vec::with_capacity(fd.params.len());
        let mut param_tys = Vec::with_capacity(fd.params.len());
        for p in &fd.params {
            if !seen_params.insert(p.name.clone()) {
                let mut diag = Diagnostic::user_source_with_span(
                    "E-MINILANG-BIND",
                    "bind",
                    format!("duplicate parameter `{}` in function `{}`", p.name, fd.name),
                    SourceSpan {
                        file: file.clone(),
                        start: p.name_span.start,
                        end: p.name_span.end,
                    },
                    "give each parameter a distinct name",
                );
                diag.anchor = Some(format!("fn:{}/param:{}:dup", fd.name, p.name));
                env.push_diag(*diag);
            }
            let pty =
                env.resolve_type_ref(&file, &p.ty, &format!("fn:{}/param:{}", fd.name, p.name));
            param_names.push(p.name.clone());
            param_spans.push(p.name_span.clone());
            param_tys.push(pty);
        }
        let ret_ty = env.resolve_type_ref(&file, &fd.ret_ty, &format!("fn:{}/ret", fd.name));

        // Validate `main` signature against EntrySignaturePolicy::I32Return
        if fd.name == "main"
            && (!param_tys.is_empty() || (ret_ty != MiniType::I32 && ret_ty != MiniType::Error))
        {
            let mut diag = Diagnostic::user_source_with_span(
                "E-MINILANG-ENTRY",
                "bind",
                "invalid `main` function signature: `main` must take no parameters and return `i32`",
                SourceSpan {
                    file: file.clone(),
                    start: fd.name_span.start,
                    end: fd.name_span.end,
                },
                "declare `pub fn main() -> i32 { ... }` or `fn main() -> i32 { ... }`",
            );
            diag.expected = Some(Box::new(json!("fn() -> i32")));
            diag.actual = Some(Box::new(json!(format!(
                "fn({}) -> {}",
                param_tys
                    .iter()
                    .map(|&t| env.type_name(t))
                    .collect::<Vec<_>>()
                    .join(", "),
                env.type_name(ret_ty)
            ))));
            diag.anchor = Some("fn:main/entry".to_owned());
            diag.constraint_id = Some("entry.executable".to_owned());
            env.push_diag(*diag);
        }

        let canonical_name = if fd.name == "main" {
            "main".to_owned()
        } else {
            format!("{}::{}", env.module_id, fd.name)
        };
        let local_fn_idx = env.local_fns.len();
        if env.collect_facts {
            let param_strs: Vec<String> = param_tys.iter().map(|&t| env.type_name(t)).collect();
            let ret_str = env.type_name(ret_ty);
            let def_digest = digest_bytes(env.snippet(&file, &fd.span).as_bytes());
            env.facts.declare(
                &canonical_name,
                &file,
                &fd.name_span,
                EntityKind::FunctionV2 {
                    params: param_strs,
                    results: vec![ret_str],
                    definition_digest: Some(def_digest),
                },
            );
        }
        env.local_fns.push(LocalFnInfo {
            name: fd.name.clone(),
            canonical_name,
            is_pub: fd.is_pub || fd.name == "main",
            file: file.clone(),
            name_span: fd.name_span.clone(),
            param_names,
            param_spans,
            params: param_tys,
            ret_ty,
            local_fn_idx,
        });
        env.local_fn_by_name.insert(fd.name.clone(), local_fn_idx);
        accepted_fns.push((local_fn_idx, file, fd));
    }

    // Pass 5: Type-check and lower all function bodies (continuing across errors!)
    let mut lowered_fns: Vec<Option<FunctionIrV2>> = vec![None; env.local_fns.len()];
    for (fn_idx, file, fd) in &accepted_fns {
        let ir_fn = check_and_lower_fn(&mut env, *fn_idx, file, fd);
        lowered_fns[*fn_idx] = ir_fn;
    }

    if env.bag.has_errors() {
        return FrontendUnitOutput {
            module_id: env.module_id,
            source_digest,
            interface_digest: String::new(),
            module_ir: None,
            facts: env.facts,
            diagnostics: env.bag,
        };
    }

    // Pass 6: Assemble verified `ModuleIrV2`
    let mut functions = Vec::with_capacity(lowered_fns.len());
    for f_opt in lowered_fns {
        let Some(f) = f_opt else {
            return FrontendUnitOutput {
                module_id: env.module_id,
                source_digest,
                interface_digest: String::new(),
                module_ir: None,
                facts: env.facts,
                diagnostics: env.bag,
            };
        };
        functions.push(f);
    }

    let mut exports = Vec::with_capacity(env.local_fns.len());
    for finfo in &env.local_fns {
        let params: Vec<TypeId> = finfo
            .params
            .iter()
            .filter_map(|&t| env.ir_type(t))
            .collect();
        let results: Vec<TypeId> = env.ir_type(finfo.ret_ty).into_iter().collect();
        exports.push(ExportFunc {
            symbol: finfo.canonical_name.clone(),
            local_fn_idx: finfo.local_fn_idx,
            params,
            results,
            is_public: finfo.is_pub,
        });
    }

    let mut module_ir = ModuleIrV2 {
        module_id: env.module_id.clone(),
        language_profile: MINILANG_PROFILE.to_owned(),
        target: ctx.target.to_owned(),
        snapshot_id: ctx.snapshot_id.to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        interface_digest: String::new(),
        local_type_table: env.table,
        exports,
        imports: env.imports_ir,
        functions,
        init_functions: Vec::new(),
        itables: Vec::new(),
    };
    let interface_digest = module_ir.compute_interface_digest();
    module_ir.interface_digest = interface_digest.clone();

    FrontendUnitOutput {
        module_id: env.module_id,
        source_digest,
        interface_digest,
        module_ir: Some(module_ir),
        facts: env.facts,
        diagnostics: env.bag,
    }
}

use super::*;

pub(super) fn extract_go1_dependencies(
    ws: &WorkspaceSnapshot,
) -> Result<FrontendDependencyGraph, DiagnosticBag> {
    let mut node_set: BTreeSet<FrontendGraphNode> = BTreeSet::new();
    let mut edge_set: BTreeSet<FrontendGraphEdge> = BTreeSet::new();
    let mut module_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mod_nodes: BTreeSet<String> = ws.modules.iter().map(|m| m.module_id.clone()).collect();

    let (headers, bag) = go1::packages::scan_workspace_go_packages_bag(ws, Default::default());
    if bag.has_errors() {
        return Err(bag);
    }

    for (mid, hdr) in &headers {
        let mut deps = Vec::new();
        for imp in &hdr.imports {
            let sp = Some(SourceSpan {
                file: imp.file.clone(),
                start: imp.span.start,
                end: imp.span.end,
            });
            if mod_nodes.contains(&imp.path) {
                deps.push(imp.path.clone());
                edge_set.insert(FrontendGraphEdge {
                    from: mid.clone(),
                    to: imp.path.clone(),
                    kind: "imports",
                    source: sp,
                });
            } else if go1::packages::is_known_virtual_go_stdlib(&imp.path) {
                let sid = format!("stdlib:{}", imp.path);
                node_set.insert(FrontendGraphNode {
                    id: sid.clone(),
                    kind: "stdlib",
                    label: imp.path.clone(),
                    path: None,
                    module_id: None,
                });
                edge_set.insert(FrontendGraphEdge {
                    from: mid.clone(),
                    to: sid,
                    kind: "links_stdlib",
                    source: sp,
                });
            }
        }
        deps.sort();
        deps.dedup();
        module_deps.insert(mid.clone(), deps);
    }

    Ok(FrontendDependencyGraph {
        extra_nodes: node_set.into_iter().collect(),
        extra_edges: edge_set.into_iter().collect(),
        module_deps,
    })
}

pub(super) fn is_go_convertible_numeric(name: &str) -> bool {
    matches!(
        name,
        "int"
            | "uint"
            | "uintptr"
            | "int8"
            | "int16"
            | "int32"
            | "int64"
            | "uint8"
            | "uint16"
            | "uint32"
            | "uint64"
            | "float32"
            | "float64"
    )
}

pub(super) fn build_go1_v3_suggestion(
    diagnostic: &Diagnostic,
    snapshot: &Snapshot,
) -> Option<DiagnosticSuggestion> {
    if diagnostic.code != "E-TYPE-ASSIGN" {
        return None;
    }
    let expected = diagnostic.expected.as_deref().and_then(|v| v.as_str())?;
    let actual = diagnostic.actual.as_deref().and_then(|v| v.as_str())?;
    if !is_go_convertible_numeric(expected) || !is_go_convertible_numeric(actual) {
        return None;
    }
    let span = diagnostic.primary.as_ref()?;
    let file = snapshot
        .files
        .iter()
        .find(|f| f.logical_path == span.file)?;
    let expr_bytes = file.bytes.get(span.start..span.end)?;
    let expr_text = std::str::from_utf8(expr_bytes).ok()?;
    if expr_text.is_empty() {
        return None;
    }
    let replacement = format!("{expected}({expr_text})");
    SuggestionBuilder::single_edit(
        snapshot,
        &span.file,
        span.start,
        span.end,
        replacement.clone(),
        Applicability::MachineApplicable,
        format!("convert explicitly: `{replacement}`"),
    )
}

// ============================================================================
// 2. Go0Frontend (`go0/0.1`)
// ============================================================================

pub struct Go0Frontend;

impl LanguageFrontend for Go0Frontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: GO0_PROFILE.to_owned(),
            language_family: "go".to_owned(),
            target: TARGET.to_owned(),
            ir_version: IrVersion::V1,
            supports_workspace_manifest: false,
            allow_inserted_lex_spans: true,
            header_extensions: Vec::new(),
            source_extensions: vec![".go0".to_owned(), ".go".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: false,
            supports_parallel_modules: false,
            supports_multi_error_recovery: false,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::WholeProjectV1
    }

    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        Ok(empty_module_deps(ws))
    }

    fn compile_project(&self, ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
        let mut facts = AnalysisFacts::default();
        let res = go0::compile_with_cache(
            &ctx.workspace.snapshot.files,
            ctx.target,
            ctx.snapshot_id,
            ctx.require_entry,
            ctx.collect_facts.then_some(&mut facts),
            ctx.lex_cache
                .as_mut()
                .map(|c| &mut **c as &mut dyn LexCache),
            ctx.body_cache_v1
                .as_mut()
                .map(|c| &mut **c as &mut dyn BodyCache),
        );
        match res {
            Ok(prog) => FrontendProjectOutput {
                program: prog.map_or(FrontendProgram::None, FrontendProgram::V1),
                facts,
                diagnostics: DiagnosticBag::new(ctx.limits),
                package_interfaces: BTreeMap::new(),
            },
            Err(diag) => {
                let mut bag = DiagnosticBag::new(ctx.limits);
                bag.push_boxed(diag);
                FrontendProjectOutput {
                    program: FrontendProgram::None,
                    facts,
                    diagnostics: bag,
                    package_interfaces: BTreeMap::new(),
                }
            }
        }
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        vec![
            ExplainRule {
                explain_id: "E-GO0-CALL-TYPE".to_owned(),
                code: "E-GO0-CALL-TYPE".to_owned(),
                category: "user_source".to_owned(),
                stage: "type_check".to_owned(),
                summary: "Go0 call argument type mismatch".to_owned(),
                rule: "argument types must match the parameter type".to_owned(),
                applicable_profiles: vec![GO0_PROFILE.to_owned()],
                examples: Vec::new(),
            },
            ExplainRule {
                explain_id: "type.argument".to_owned(),
                code: "E-GO0-CALL-TYPE".to_owned(),
                category: "user_source".to_owned(),
                stage: "type_check".to_owned(),
                summary: "Call argument type mismatch".to_owned(),
                rule: "argument types must match the parameter type".to_owned(),
                applicable_profiles: vec![GO0_PROFILE.to_owned()],
                examples: vec![ExplainExample {
                    bad: "take(true)".to_owned(),
                    good: "take(1)".to_owned(),
                    note: None,
                }],
            },
        ]
    }
}

// ============================================================================
// 4. Go1V2Frontend (`go1/0.2`)
// ============================================================================

pub struct Go1V2Frontend;

impl LanguageFrontend for Go1V2Frontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: GO1_PROFILE.to_owned(),
            language_family: "go".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: false,
            allow_inserted_lex_spans: true,
            header_extensions: Vec::new(),
            source_extensions: vec![".go".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: false,
            supports_parallel_modules: false,
            supports_multi_error_recovery: true,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::WholeProjectV2
    }

    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        extract_go1_dependencies(ws)
    }

    fn compile_project(&self, ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
        let mut facts = AnalysisFacts::default();
        let (prog, bag) = if ctx.require_entry {
            go1::compile_with_cache_bag(
                &ctx.workspace.snapshot.files,
                ctx.target,
                ctx.snapshot_id,
                true,
                ctx.collect_facts.then_some(&mut facts),
                ctx.lex_cache
                    .as_mut()
                    .map(|c| &mut **c as &mut dyn LexCache),
                ctx.body_cache_v2
                    .as_mut()
                    .map(|c| &mut **c as &mut dyn BodyCacheV2),
                ctx.limits,
            )
        } else {
            go1::compile_check_bag(
                &ctx.workspace.snapshot.files,
                ctx.target,
                ctx.snapshot_id,
                ctx.collect_facts.then_some(&mut facts),
                ctx.lex_cache
                    .as_mut()
                    .map(|c| &mut **c as &mut dyn LexCache),
                ctx.body_cache_v2
                    .as_mut()
                    .map(|c| &mut **c as &mut dyn BodyCacheV2),
                ctx.limits,
            )
        };
        FrontendProjectOutput {
            program: prog.map_or(FrontendProgram::None, FrontendProgram::V2),
            facts,
            diagnostics: bag,
            package_interfaces: BTreeMap::new(),
        }
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        go1_explain_rules(GO1_PROFILE)
    }
}

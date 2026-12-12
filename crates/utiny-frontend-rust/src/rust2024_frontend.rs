use super::*;

/// Rust 2024 language frontend (`ModularV2`, P3.2c mixed-language C ABI).
pub struct Rust2024Frontend;

impl LanguageFrontend for Rust2024Frontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: RUST2024_PROFILE.to_owned(),
            language_family: "rust".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".rs".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: true,
            // Whole-project parallelism is handled inside the frontend, not
            // via the driver's v3 module-parallel pipeline.
            supports_parallel_modules: false,
            supports_multi_error_recovery: true,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        // P3.2c: rust2024 modules compile as self-contained ModularV2 units,
        // which is what unlocks mixed-language (C + rust) workspaces.
        CompilationMode::ModularV2
    }

    fn discover_workspace(&self, root: &Path) -> Option<DiagnosticResult<ProjectInput>> {
        let cargo = root.join("Cargo.toml");
        if cargo.is_file() {
            Some(ProjectInput::from_cargo_root(root.to_path_buf()))
        } else {
            None
        }
    }

    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        extract_rust_dependencies(ws)
    }

    fn compile_project(&self, ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
        compile_rust_project(ctx)
    }

    fn unit_granularity(&self) -> UnitGranularity {
        // One self-contained crate per workspace module (SPEC-ABI-001 11.2:
        // cross-crate references into other workspace modules are out of
        // scope for utiny.abi.v1 mixed workspaces).
        UnitGranularity::PerModule
    }

    fn prepare_unit_key(
        &self,
        ws: &WorkspaceSnapshot,
        module: &ModuleSnapshot,
        dep_interfaces: &BTreeMap<String, String>,
    ) -> Result<UnitCacheInput, DiagnosticBag> {
        prepare_rust_unit_key(ws, module, dep_interfaces)
    }

    fn compile_unit(&self, ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
        compile_rust_unit(ctx)
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        explain::rust2024_explain_rules()
    }
}

// ============================================================================
// Dependency extraction for `utiny graph`
// ============================================================================

pub(crate) fn extract_rust_dependencies(
    ws: &WorkspaceSnapshot,
) -> Result<FrontendDependencyGraph, DiagnosticBag> {
    let mut node_set: BTreeSet<FrontendGraphNode> = BTreeSet::new();
    let mut edge_set: BTreeSet<FrontendGraphEdge> = BTreeSet::new();
    let mut module_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();

    let files: Vec<RustSourceFile> = ws
        .snapshot
        .files
        .iter()
        .filter_map(|f| {
            std::str::from_utf8(&f.bytes).ok().map(|s| RustSourceFile {
                logical_path: f.logical_path.clone(),
                text: s.to_owned(),
            })
        })
        .collect();
    let module_ids: Vec<String> = ws.modules.iter().map(|m| m.module_id.clone()).collect();
    let crates = sema::plan_crates(&files, &module_ids);

    let mut bag = DiagnosticBag::new(utiny_core::diagnostic::DiagnosticLimits::default());
    for krate in &crates {
        let mut shared_macros = BTreeMap::new();
        let mut crate_files: Vec<&RustSourceFile> = files
            .iter()
            .filter(|f| sema::file_module_path(krate, &f.logical_path).is_some())
            .collect();
        crate_files.sort_by(|a, b| a.logical_path.cmp(&b.logical_path));
        node_set.insert(FrontendGraphNode {
            id: krate.name.clone(),
            kind: "module",
            label: krate.name.clone(),
            path: Some(krate.root_file.clone()),
            module_id: Some(krate.name.clone()),
        });
        for f in crate_files {
            node_set.insert(FrontendGraphNode {
                id: format!("file:{}", f.logical_path),
                kind: "file",
                label: f.logical_path.clone(),
                path: Some(f.logical_path.clone()),
                module_id: Some(krate.name.clone()),
            });
            let tokens = lexer::lex_file(&f.logical_path, &f.text, &mut bag);
            let expanded = macro_expand::expand_macros(tokens, &mut shared_macros, &mut bag);
            // Lightweight edge scan over use/mod declarations (no full parse needed: parse and
            // recover silently for graph purposes).
            let ast = parser::parse_file(
                &f.logical_path,
                expanded,
                utiny_core::diagnostic::DiagnosticLimits::default(),
                &mut DiagnosticBag::new(utiny_core::diagnostic::DiagnosticLimits::default()),
            );
            for item in &ast.items {
                match &item.kind {
                    ast::ItemKind::Mod { name, items } => {
                        if items.is_none() {
                            for cand in [
                                format!("{}/{name}.rs", krate.src_dir),
                                format!("{}/{name}/mod.rs", krate.src_dir),
                            ] {
                                if files.iter().any(|x| x.logical_path == cand) {
                                    edge_set.insert(FrontendGraphEdge {
                                        from: format!("file:{}", f.logical_path),
                                        to: format!("file:{cand}"),
                                        kind: "imports",
                                        source: Some(item.span.clone()),
                                    });
                                }
                            }
                        }
                    }
                    ast::ItemKind::Use(tree) => {
                        let first = tree.prefix.first().cloned().unwrap_or_default();
                        if utiny_stdlib::rust2024_stdlib::is_virtual_std_root(&first) {
                            let sid = format!("stdlib:{first}");
                            node_set.insert(FrontendGraphNode {
                                id: sid.clone(),
                                kind: "stdlib",
                                label: first.clone(),
                                path: None,
                                module_id: None,
                            });
                            edge_set.insert(FrontendGraphEdge {
                                from: format!("file:{}", f.logical_path),
                                to: sid,
                                kind: "links_stdlib",
                                source: Some(tree.span.clone()),
                            });
                        } else if first != "crate" && first != "self" && first != "super" {
                            for other in &crates {
                                // FIX-03: `use <own crate name> ...` (e.g.
                                // rust-anyhow/src/lib.rs:286 `pub use anyhow as
                                // format_err;`) is a legal Rust-2018 self-reference,
                                // not a cross-crate import; a self edge here makes
                                // find_cycles report a bogus E-DEP-CYCLE.
                                if other.name == first && other.name != krate.name {
                                    edge_set.insert(FrontendGraphEdge {
                                        from: krate.name.clone(),
                                        to: other.name.clone(),
                                        kind: "imports",
                                        source: Some(tree.span.clone()),
                                    });
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        module_deps.entry(krate.name.clone()).or_default();
    }
    // Cross-crate deps from crate name references.
    let mut sorted_deps: Vec<String> = edge_set
        .iter()
        .filter(|e| e.kind == "imports" && !e.from.starts_with("file:"))
        .map(|e| e.to.clone())
        .collect();
    sorted_deps.sort();
    sorted_deps.dedup();
    for e in &edge_set {
        if e.kind == "imports" && !e.from.starts_with("file:") {
            module_deps
                .entry(e.from.clone())
                .or_default()
                .push(e.to.clone());
        }
    }
    for deps in module_deps.values_mut() {
        deps.sort();
        deps.dedup();
    }

    Ok(FrontendDependencyGraph {
        extra_nodes: node_set.into_iter().collect(),
        extra_edges: edge_set.into_iter().collect(),
        module_deps,
    })
}

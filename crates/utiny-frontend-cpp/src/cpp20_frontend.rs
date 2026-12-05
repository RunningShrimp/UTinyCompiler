use super::*;

pub struct Cpp20Frontend;

impl LanguageFrontend for Cpp20Frontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: CPP20_PROFILE.to_owned(),
            language_family: "cpp".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: vec![
                ".hpp".to_owned(),
                ".hh".to_owned(),
                ".hxx".to_owned(),
                ".h".to_owned(),
            ],
            source_extensions: vec![".cpp".to_owned(), ".cc".to_owned(), ".cxx".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::ModularV2
    }

    fn unit_granularity(&self) -> UnitGranularity {
        UnitGranularity::PerFile
    }

    fn discover_workspace(&self, root: &Path) -> Option<DiagnosticResult<ProjectInput>> {
        let cmake = root.join("CMakeLists.txt");
        if cmake.is_file() {
            return Some(ProjectInput::from_cmake_root(root.to_path_buf()));
        }
        let cc = root.join("compile_commands.json");
        if cc.is_file() {
            return Some(ProjectInput::from_compile_commands(root.to_path_buf(), cc));
        }
        None
    }

    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        extract_cpp_dependencies(ws)
    }

    fn prepare_unit_key(
        &self,
        ws: &WorkspaceSnapshot,
        module: &ModuleSnapshot,
        dep_interfaces: &BTreeMap<String, String>,
    ) -> Result<UnitCacheInput, DiagnosticBag> {
        prepare_cpp_unit_key(ws, module, dep_interfaces)
    }

    fn compile_unit(&self, ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
        compile_cpp_unit(ctx)
    }

    fn stdlib_archives(&self, ws: &WorkspaceSnapshot) -> Vec<&'static VerifiedLibraryArchive> {
        if ws.stdlib {
            vec![cpp20_stdlib_archive()]
        } else {
            Vec::new()
        }
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        explain::cpp20_explain_rules()
    }

    fn build_suggestion(
        &self,
        _diagnostic: &Diagnostic,
        _snapshot: &Snapshot,
    ) -> Option<DiagnosticSuggestion> {
        None
    }
}

// ============================================================================
// Helpers
// ============================================================================

/// Builds the C++ header map: virtual STL headers + workspace headers.
pub(crate) fn cpp_header_map(
    ws: &WorkspaceSnapshot,
) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let virtual_headers = if ws.stdlib {
        virtual_cpp20_headers()
    } else {
        BTreeMap::new()
    };
    let mut header_map = virtual_headers.clone();
    for h in &ws.headers {
        if let Ok(s) = std::str::from_utf8(&h.bytes) {
            header_map.insert(h.logical_path.clone(), s.to_owned());
        }
    }
    (virtual_headers, header_map)
}

/// C++ predefined macros injected for every translation unit.
pub(crate) fn cpp_defines(
    ws: &WorkspaceSnapshot,
    module: &ModuleSnapshot,
) -> BTreeMap<String, String> {
    let mut defs = ws.defines.clone();
    defs.extend(module.defines.clone());
    defs.entry("__cplusplus".to_owned())
        .or_insert_with(|| "202002L".to_owned());
    defs.entry("__UTINY_CPP__".to_owned())
        .or_insert_with(|| "1".to_owned());
    defs
}

/// Detects explicitly-unsupported host headers (`SPEC-CPP-001 §4`).
pub(crate) fn check_unsupported_includes(src: &str, file: &str, bag: &mut DiagnosticBag) -> bool {
    let mut found = false;
    for (lineno, line) in src.lines().enumerate() {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("#include") {
            let rest = rest.trim_start();
            let name = if let Some(stripped) = rest.strip_prefix('<') {
                stripped.split('>').next()
            } else if let Some(stripped) = rest.strip_prefix('"') {
                stripped.split('"').next()
            } else {
                None
            };
            if let Some(h) = name {
                if is_unsupported_host_cpp_header(h) {
                    let mut d = Diagnostic::user_source_with_span(
                        "E-CPP-UNSUPPORTED",
                        "type_check",
                        format!("header <{h}> is outside the deterministic VM profile boundary"),
                        SourceSpan {
                            file: file.to_owned(),
                            start: lineno,
                            end: lineno + 1,
                        },
                        "use deterministic virtual STL equivalents (<vector>, <string>, <map>, <memory>)",
                    );
                    d.category = "unsupported_feature".to_owned();
                    d.constraint_id = Some("recognized_unsupported".to_owned());
                    d.note.push(format!("recognized_unsupported: <{h}>"));
                    bag.push_boxed(d);
                    found = true;
                }
            }
        }
    }
    found
}

pub(crate) fn extract_cpp_dependencies(
    ws: &WorkspaceSnapshot,
) -> Result<FrontendDependencyGraph, DiagnosticBag> {
    let mut node_set: BTreeSet<FrontendGraphNode> = BTreeSet::new();
    let mut edge_set: BTreeSet<FrontendGraphEdge> = BTreeSet::new();
    let mut module_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();

    let (virtual_headers, header_map) = cpp_header_map(ws);
    for h in &ws.headers {
        node_set.insert(FrontendGraphNode {
            id: format!("header:{}", h.logical_path),
            kind: "header",
            label: h.logical_path.clone(),
            path: Some(h.logical_path.clone()),
            module_id: None,
        });
    }
    let file_map: BTreeMap<&str, &str> = ws
        .snapshot
        .files
        .iter()
        .filter_map(|f| {
            std::str::from_utf8(&f.bytes)
                .ok()
                .map(|s| (f.logical_path.as_str(), s))
        })
        .collect();
    for m in &ws.modules {
        let mut inc_dirs = m.include_dirs.clone();
        inc_dirs.extend(ws.include_dirs.iter().cloned());
        let defs = cpp_defines(ws, m);
        for f in &m.files {
            if let Some(&src) = file_map.get(f.as_str()) {
                if let Ok(unit) = utiny_frontend_cpreproc::preprocess_unit_with_mode(
                    f,
                    src,
                    &header_map,
                    &inc_dirs,
                    &defs,
                    utiny_frontend_cpreproc::CStandardMode::C23,
                ) {
                    for (from_f, to_h) in unit.include_edges {
                        let from_id = if virtual_headers.contains_key(&from_f) {
                            format!("stdlib:{from_f}")
                        } else if header_map.contains_key(&from_f) {
                            format!("header:{from_f}")
                        } else {
                            format!("file:{from_f}")
                        };
                        let is_virtual = virtual_headers.contains_key(&to_h)
                            && !ws.headers.iter().any(|h| h.logical_path == to_h);
                        let to_id = if is_virtual {
                            format!("stdlib:{to_h}")
                        } else {
                            format!("header:{to_h}")
                        };
                        node_set.insert(FrontendGraphNode {
                            id: to_id.clone(),
                            kind: if is_virtual { "stdlib" } else { "header" },
                            label: to_h.clone(),
                            path: if is_virtual { None } else { Some(to_h.clone()) },
                            module_id: None,
                        });
                        edge_set.insert(FrontendGraphEdge {
                            from: from_id,
                            to: to_id,
                            kind: if is_virtual {
                                "links_stdlib"
                            } else {
                                "includes"
                            },
                            source: None,
                        });
                    }
                }
            }
        }
        module_deps.entry(m.module_id.clone()).or_default();
    }

    Ok(FrontendDependencyGraph {
        extra_nodes: node_set.into_iter().collect(),
        extra_edges: edge_set.into_iter().collect(),
        module_deps,
    })
}

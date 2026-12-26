//! ISO C++20/23 (`cpp20/0.1`) Language Frontend (`SPEC-CPP-001`).
//!
//! Pipeline: `CMakeLists.txt` / `compile_commands.json` discovery
//! → `utiny_frontend_cpreproc` (read-only, C++ virtual STL headers + `__cplusplus`)
//! → lexer → parser → sema (decl + body) → IR v2 lowering → `.utmod`.

pub mod ast;
pub mod check;
pub mod check_expr;
pub mod explain;
pub mod lexer;
pub mod lower;
pub mod parser;
pub mod sema;
pub mod types;

use std::collections::{BTreeMap, BTreeSet};
use utiny_base::diagnostic::{Diagnostic, DiagnosticSuggestion, SourceSpan};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::diagnostic_explain::ExplainRule;
use utiny_base::source::{Snapshot, digest_bytes};
use utiny_base::workspace_model::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_NATIVE,
};
use utiny_base::workspace_model::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_frontend_spi::facts::AnalysisFacts;
use utiny_frontend_spi::profiles::CPP20_PROFILE;
use utiny_frontend_spi::spi::{
    CompilationMode, DiagnosticCatalog, FrontendDependencyGraph, FrontendGraphEdge,
    FrontendGraphNode, FrontendMetadata, FrontendUnitOutput, LanguageFrontend, UnitCacheInput,
    UnitCompileContext, UnitCompiler, UnitGranularity, WorkspaceDiscoverer,
};
use utiny_ir::v2::VerifiedLibraryArchive;
use utiny_stdlib::cpp20_stdlib::{
    cpp20_stdlib_archive, is_unsupported_host_cpp_header, virtual_cpp20_headers,
};

// --- cpp20_frontend ---
pub struct CppFrontend;
pub type Cpp20Frontend = CppFrontend;

impl FrontendMetadata for CppFrontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: utiny_frontend_spi::profiles::LANG_CPP.to_owned(),
            language_family: utiny_frontend_spi::profiles::LANG_CPP.to_owned(),
            target: TARGET_NATIVE.to_owned(),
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

    fn stdlib_archives(&self, ws: &WorkspaceSnapshot) -> Vec<&'static VerifiedLibraryArchive> {
        if ws.stdlib {
            vec![cpp20_stdlib_archive()]
        } else {
            Vec::new()
        }
    }
}

impl WorkspaceDiscoverer for CppFrontend {
    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        extract_cpp_dependencies(ws)
    }
}

impl UnitCompiler for CppFrontend {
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
}

impl DiagnosticCatalog for CppFrontend {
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

impl LanguageFrontend for CppFrontend {
    fn as_unit_compiler(&self) -> Option<&dyn UnitCompiler> {
        Some(self)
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

// --- prepare_cpp_unit_key_fn ---
pub(crate) fn prepare_cpp_unit_key(
    ws: &WorkspaceSnapshot,
    module: &ModuleSnapshot,
    dep_interfaces: &BTreeMap<String, String>,
) -> Result<UnitCacheInput, DiagnosticBag> {
    let (_, header_map) = cpp_header_map(ws);
    let mut inc_dirs = ws.include_dirs.clone();
    inc_dirs.extend(module.include_dirs.iter().cloned());
    let defs = cpp_defines(ws, module);

    let mut expanded_digests = Vec::with_capacity(module.files.len());
    let mut key_buf = Vec::new();
    key_buf.extend_from_slice(b"utiny.cpp20.unit.key.v1\0");
    key_buf.extend_from_slice(module.module_id.as_bytes());
    key_buf.push(0);

    let mut bag = DiagnosticBag::default();
    for fpath in &module.files {
        let Some(cf) = ws.snapshot.files.iter().find(|f| f.logical_path == *fpath) else {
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
        let unsupported = check_unsupported_includes(src, fpath, &mut bag);
        if unsupported {
            continue;
        }
        let (unit_opt, ubag) = utiny_frontend_cpreproc::preprocess_unit_bag_with_mode_and_forced(
            fpath,
            src,
            &header_map,
            &inc_dirs,
            &defs,
            utiny_frontend_cpreproc::CStandardMode::C23,
            &ws.forced_includes,
            Default::default(),
        );
        bag.merge(ubag);
        if let Some(unit) = unit_opt {
            let d = digest_bytes(unit.expanded.as_bytes());
            key_buf.extend_from_slice(fpath.as_bytes());
            key_buf.push(b':');
            key_buf.extend_from_slice(d.as_bytes());
            key_buf.push(b'\n');
            expanded_digests.push(d);
        }
    }
    if bag.has_errors() {
        return Err(bag);
    }
    for (k, v) in &defs {
        key_buf.extend_from_slice(b"D:");
        key_buf.extend_from_slice(k.as_bytes());
        key_buf.push(b'=');
        key_buf.extend_from_slice(v.as_bytes());
        key_buf.push(b'\n');
    }
    for inc in &inc_dirs {
        key_buf.extend_from_slice(b"I:");
        key_buf.extend_from_slice(inc.as_bytes());
        key_buf.push(b'\n');
    }
    for fi in &ws.forced_includes {
        key_buf.extend_from_slice(b"FI:");
        key_buf.extend_from_slice(fi.as_bytes());
        key_buf.push(b'\n');
    }
    for diag in bag.items() {
        key_buf.extend_from_slice(b"W:");
        if let Ok(encoded) = utiny_base::serde_json::to_vec(diag) {
            key_buf.extend_from_slice(&encoded);
        } else {
            key_buf.extend_from_slice(diag.code.as_bytes());
            key_buf.push(b':');
            key_buf.extend_from_slice(diag.severity.as_bytes());
            key_buf.push(b':');
            key_buf.extend_from_slice(diag.message.as_bytes());
        }
        key_buf.push(b'\n');
    }
    for (dep_id, dep_iface) in dep_interfaces {
        key_buf.extend_from_slice(b"dep:");
        key_buf.extend_from_slice(dep_id.as_bytes());
        key_buf.push(b'=');
        key_buf.extend_from_slice(dep_iface.as_bytes());
        key_buf.push(b'\n');
    }
    let source_digest = if expanded_digests.len() == 1 {
        expanded_digests.remove(0)
    } else {
        digest_bytes(&key_buf)
    };
    Ok(UnitCacheInput {
        source_digest,
        cache_key_material: key_buf,
    })
}

pub(crate) fn compile_cpp_unit(ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
    let (_, header_map) = cpp_header_map(ctx.workspace);
    let mut inc_dirs = ctx.workspace.include_dirs.clone();
    inc_dirs.extend(ctx.module.include_dirs.iter().cloned());
    let defs = cpp_defines(ctx.workspace, ctx.module);

    let mut bag = DiagnosticBag::new(ctx.limits);
    let mut preprocessed_units = Vec::with_capacity(ctx.module.files.len());
    let mut digest_material = Vec::new();
    let mut single_digest: Option<String> = None;

    for fpath in &ctx.module.files {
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
        let unsupported = check_unsupported_includes(src, fpath, &mut bag);
        if unsupported {
            continue;
        }
        let (unit_opt, ubag) = utiny_frontend_cpreproc::preprocess_unit_bag_with_mode_and_forced(
            fpath,
            src,
            &header_map,
            &inc_dirs,
            &defs,
            utiny_frontend_cpreproc::CStandardMode::C23,
            &ctx.workspace.forced_includes,
            ctx.limits,
        );
        bag.merge(ubag);
        if let Some(unit) = unit_opt {
            let d = digest_bytes(unit.expanded.as_bytes());
            digest_material.extend_from_slice(fpath.as_bytes());
            digest_material.push(b':');
            digest_material.extend_from_slice(d.as_bytes());
            digest_material.push(b'\n');
            if ctx.module.files.len() == 1 {
                single_digest = Some(d);
            }
            preprocessed_units.push((fpath.clone(), unit));
        }
    }

    let source_digest = single_digest.unwrap_or_else(|| digest_bytes(&digest_material));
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

    let mut facts = AnalysisFacts::default();
    // Template instantiation recurses up to MAX_TEMPLATE_DEPTH (64) levels of
    // sema frames; on 2 MiB worker/test stacks that can overflow, so run the
    // frontend pipeline on a dedicated large-stack thread (rustc-style).
    let tu_inputs: Vec<(String, String)> = preprocessed_units
        .iter()
        .map(|(p, u)| (p.clone(), u.expanded.clone()))
        .collect();
    let module_id = ctx.module.module_id.clone();
    let (mod_opt, mut compile_bag) = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(64 * 1024 * 1024)
            .spawn_scoped(scope, || {
                lower::compile_tu_module_bag(
                    &module_id,
                    &tu_inputs,
                    ctx.target,
                    ctx.snapshot_id,
                    ctx.limits,
                    CPP20_PROFILE,
                )
            })
            .expect("spawn cpp20 frontend thread")
            .join()
            .unwrap_or_else(|e| std::panic::resume_unwind(e))
    });
    compile_bag.map_diagnostics(|d| {
        if let Some(ref primary) = d.primary {
            if let Some((_, unit)) = preprocessed_units.iter().find(|(p, _)| p == &primary.file) {
                utiny_frontend_cpreproc::attach_preproc_provenance(d, unit);
            }
        }
    });
    bag.merge(compile_bag);

    let interface_digest = mod_opt
        .as_ref()
        .map(|m| m.interface_digest.clone())
        .unwrap_or_default();
    let _ = &mut facts;

    FrontendUnitOutput {
        module_id: ctx.module.module_id.clone(),
        source_digest,
        interface_digest,
        module_ir: mod_opt,
        facts,
        diagnostics: bag,
    }
}

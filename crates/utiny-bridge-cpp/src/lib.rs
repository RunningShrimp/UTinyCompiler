//! Thin upstream `clang++` C++ bridge (`CompilationMode::NativeBridge`).

pub mod abi;
pub mod compiler;
pub mod diagnostics;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::diagnostic_explain::ExplainRule;
use utiny_base::workspace_model::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_NATIVE, WorkspaceSnapshot,
};
use utiny_frontend_spi::profiles::LANG_CPP;
use utiny_frontend_spi::spi::{
    BridgeCompileContext, BridgeCompileOutput, CompilationMode, DiagnosticCatalog,
    FrontendDependencyGraph, FrontendGraphEdge, FrontendGraphNode, FrontendMetadata,
    LanguageFrontend, UpstreamBridge, WorkspaceDiscoverer,
};

pub struct CppBridgeFrontend;

pub type CppFrontend = CppBridgeFrontend;
pub type Cpp20Frontend = CppBridgeFrontend;

impl FrontendMetadata for CppBridgeFrontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: LANG_CPP.to_owned(),
            language_family: LANG_CPP.to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V3,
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
            supports_stdlib: false,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::NativeBridge
    }
}

fn normalize_rel(raw: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for seg in raw.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn is_cpp_scan_file(path: &str) -> bool {
    path.ends_with(".cpp")
        || path.ends_with(".cc")
        || path.ends_with(".cxx")
        || path.ends_with(".hpp")
        || path.ends_with(".hh")
        || path.ends_with(".hxx")
        || path.ends_with(".h")
}

fn resolve_quoted_include(
    from_file: &str,
    target: &str,
    include_dirs: &[String],
    known_files: &BTreeSet<String>,
) -> Option<String> {
    if let Some(parent) = Path::new(from_file).parent() {
        let p = parent.to_string_lossy();
        let joined = if p.is_empty() {
            target.to_owned()
        } else {
            format!("{p}/{target}")
        };
        if let Some(norm) = normalize_rel(&joined) {
            if known_files.contains(&norm) {
                return Some(norm);
            }
        }
    }
    for dir in include_dirs {
        let d = dir.trim_end_matches('/');
        let joined = if d.is_empty() || d == "." {
            target.to_owned()
        } else {
            format!("{d}/{target}")
        };
        if let Some(norm) = normalize_rel(&joined) {
            if known_files.contains(&norm) {
                return Some(norm);
            }
        }
    }
    None
}

impl WorkspaceDiscoverer for CppBridgeFrontend {
    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        let mut nodes: BTreeSet<FrontendGraphNode> = BTreeSet::new();
        let mut edges: BTreeSet<FrontendGraphEdge> = BTreeSet::new();
        let mut module_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();

        let known_files: BTreeSet<String> = ws
            .snapshot
            .files
            .iter()
            .chain(ws.headers.iter())
            .map(|f| f.logical_path.replace('\\', "/"))
            .collect();

        let mut file_to_mod: BTreeMap<String, &str> = BTreeMap::new();
        for m in &ws.modules {
            module_deps.entry(m.module_id.clone()).or_default();
            for f in &m.files {
                file_to_mod.insert(f.replace('\\', "/"), m.module_id.as_str());
            }
        }

        let mut all_captured: BTreeMap<String, &[u8]> = BTreeMap::new();
        for f in ws.snapshot.files.iter().chain(ws.headers.iter()) {
            let norm = f.logical_path.replace('\\', "/");
            if is_cpp_scan_file(&norm) {
                all_captured.entry(norm).or_insert(f.bytes.as_slice());
            }
        }

        for (norm_path, bytes) in all_captured {
            let Ok(src) = std::str::from_utf8(bytes) else {
                continue;
            };
            let from_id = format!("file:{norm_path}");
            let owner_mod = file_to_mod.get(&norm_path).copied();
            for (inc, is_angle) in abi::extract_cpp_includes(src) {
                let resolved = if !is_angle {
                    resolve_quoted_include(&norm_path, &inc, &ws.include_dirs, &known_files)
                } else {
                    None
                };
                if let Some(target_file) = resolved {
                    edges.insert(FrontendGraphEdge {
                        from: from_id.clone(),
                        to: format!("file:{target_file}"),
                        kind: "include",
                        source: None,
                    });
                } else {
                    let id = format!("cpp_header:{inc}");
                    nodes.insert(FrontendGraphNode {
                        id: id.clone(),
                        kind: "header",
                        label: inc,
                        path: None,
                        module_id: owner_mod.map(str::to_owned),
                    });
                    edges.insert(FrontendGraphEdge {
                        from: from_id.clone(),
                        to: id,
                        kind: "include",
                        source: None,
                    });
                }
            }
        }

        Ok(FrontendDependencyGraph {
            extra_nodes: nodes.into_iter().collect(),
            extra_edges: edges.into_iter().collect(),
            module_deps,
        })
    }
}

impl DiagnosticCatalog for CppBridgeFrontend {
    fn explain_rules(&self) -> Vec<ExplainRule> {
        diagnostics::cpp_bridge_explain_rules()
    }
}

impl UpstreamBridge for CppBridgeFrontend {
    fn compile_bridge(&self, ctx: &BridgeCompileContext<'_>) -> BridgeCompileOutput {
        compiler::compile_cpp_bridge(ctx)
    }
}

impl LanguageFrontend for CppBridgeFrontend {
    fn as_upstream_bridge(&self) -> Option<&dyn UpstreamBridge> {
        Some(self)
    }
}

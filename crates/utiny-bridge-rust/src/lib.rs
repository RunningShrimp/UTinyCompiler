//! Thin upstream stable `rustc`/`cargo` bridge (`CompilationMode::NativeBridge`).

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
use utiny_frontend_spi::profiles::LANG_RUST;
use utiny_frontend_spi::spi::{
    BridgeCompileContext, BridgeCompileOutput, CompilationMode, DiagnosticCatalog,
    FrontendDependencyGraph, FrontendGraphEdge, FrontendGraphNode, FrontendMetadata,
    LanguageFrontend, UpstreamBridge, WorkspaceDiscoverer,
};

pub struct RustBridgeFrontend;

pub type RustFrontend = RustBridgeFrontend;
pub type Rust2024Frontend = RustBridgeFrontend;

impl FrontendMetadata for RustBridgeFrontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: LANG_RUST.to_owned(),
            language_family: LANG_RUST.to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V3,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".rs".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: false,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::NativeBridge
    }
}

impl WorkspaceDiscoverer for RustBridgeFrontend {
    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        let mut nodes: BTreeSet<FrontendGraphNode> = BTreeSet::new();
        let mut edges: BTreeSet<FrontendGraphEdge> = BTreeSet::new();
        let mut module_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();

        let known_files: BTreeSet<&str> = ws
            .snapshot
            .files
            .iter()
            .map(|f| f.logical_path.as_str())
            .collect();
        let mut file_to_mod: BTreeMap<&str, &str> = BTreeMap::new();
        for m in &ws.modules {
            module_deps.entry(m.module_id.clone()).or_default();
            for f in &m.files {
                file_to_mod.insert(f.as_str(), m.module_id.as_str());
            }
        }

        for captured in &ws.snapshot.files {
            if !captured.logical_path.ends_with(".rs") {
                continue;
            }
            let Ok(src) = std::str::from_utf8(&captured.bytes) else {
                continue;
            };
            let from_id = format!("file:{}", captured.logical_path);
            let owner_mod = file_to_mod.get(captured.logical_path.as_str()).copied();
            let (mod_decls, use_targets) = abi::extract_rust_deps(src);
            let parent = Path::new(&captured.logical_path)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            for mname in mod_decls {
                let candidate_a = if parent.is_empty() {
                    format!("{mname}.rs")
                } else {
                    format!("{parent}/{mname}.rs")
                };
                let candidate_b = if parent.is_empty() {
                    format!("{mname}/mod.rs")
                } else {
                    format!("{parent}/{mname}/mod.rs")
                };
                let resolved = if known_files.contains(candidate_a.as_str()) {
                    Some(candidate_a)
                } else if known_files.contains(candidate_b.as_str()) {
                    Some(candidate_b)
                } else {
                    None
                };
                let target_id = if let Some(rel) = resolved {
                    format!("file:{rel}")
                } else {
                    let id = format!("rust_mod:{mname}");
                    nodes.insert(FrontendGraphNode {
                        id: id.clone(),
                        kind: "module",
                        label: mname.clone(),
                        path: None,
                        module_id: owner_mod.map(str::to_owned),
                    });
                    id
                };
                edges.insert(FrontendGraphEdge {
                    from: from_id.clone(),
                    to: target_id,
                    kind: "mod_decl",
                    source: None,
                });
            }
            for target in use_targets {
                let label = target.clone();
                let id = format!("rust_use:{target}");
                nodes.insert(FrontendGraphNode {
                    id: id.clone(),
                    kind: "import",
                    label,
                    path: None,
                    module_id: owner_mod.map(str::to_owned),
                });
                edges.insert(FrontendGraphEdge {
                    from: from_id.clone(),
                    to: id,
                    kind: "import",
                    source: None,
                });
            }
        }

        Ok(FrontendDependencyGraph {
            extra_nodes: nodes.into_iter().collect(),
            extra_edges: edges.into_iter().collect(),
            module_deps,
        })
    }
}

impl DiagnosticCatalog for RustBridgeFrontend {
    fn explain_rules(&self) -> Vec<ExplainRule> {
        diagnostics::rust_bridge_explain_rules()
    }
}

impl UpstreamBridge for RustBridgeFrontend {
    fn compile_bridge(&self, ctx: &BridgeCompileContext<'_>) -> BridgeCompileOutput {
        compiler::compile_rust_bridge(ctx)
    }
}

impl LanguageFrontend for RustBridgeFrontend {
    fn as_upstream_bridge(&self) -> Option<&dyn UpstreamBridge> {
        Some(self)
    }
}

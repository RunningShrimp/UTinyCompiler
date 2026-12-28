//! Thin upstream `go` toolchain bridge (`CompilationMode::NativeBridge`).

pub mod abi;
pub mod compiler;
pub mod diagnostics;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use utiny_base::diagnostic::{Diagnostic, DiagnosticSuggestion};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::diagnostic_explain::ExplainRule;
use utiny_base::source::Snapshot;
use utiny_base::workspace_model::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_NATIVE, WorkspaceSnapshot,
};
use utiny_frontend_spi::profiles::LANG_GO;
use utiny_frontend_spi::spi::{
    BridgeCompileContext, BridgeCompileOutput, CompilationMode, DiagnosticCatalog,
    FrontendDependencyGraph, FrontendGraphEdge, FrontendGraphNode, FrontendMetadata,
    LanguageFrontend, UpstreamBridge, WorkspaceDiscoverer,
};

pub struct GoBridgeFrontend;

pub type GoFrontend = GoBridgeFrontend;
pub type Go1V2Frontend = GoBridgeFrontend;
pub type Go1V3Frontend = GoBridgeFrontend;
pub type Go127V4Frontend = GoBridgeFrontend;

impl FrontendMetadata for GoBridgeFrontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: LANG_GO.to_owned(),
            language_family: LANG_GO.to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V3,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".go".to_owned()],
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

fn dir_of_file(path: &str) -> String {
    let parent = Path::new(path)
        .parent()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    let clean = parent.trim_matches('/');
    if clean.is_empty() || clean == "." {
        ".".to_owned()
    } else {
        clean.to_owned()
    }
}

impl WorkspaceDiscoverer for GoBridgeFrontend {
    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        let mut nodes: BTreeSet<FrontendGraphNode> = BTreeSet::new();
        let mut edges: BTreeSet<FrontendGraphEdge> = BTreeSet::new();
        let mut module_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();

        let mod_path = ws.module_path.as_deref().unwrap_or("");
        let mut dir_to_mod: BTreeMap<String, String> = BTreeMap::new();
        let mut dir_to_files: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut file_to_mod: BTreeMap<&str, &str> = BTreeMap::new();

        for m in &ws.modules {
            module_deps.entry(m.module_id.clone()).or_default();
            for f in &m.files {
                file_to_mod.insert(f.as_str(), m.module_id.as_str());
                if f.ends_with(".go") {
                    let d = dir_of_file(f);
                    dir_to_mod
                        .entry(d.clone())
                        .or_insert_with(|| m.module_id.clone());
                    dir_to_files.entry(d).or_default().push(f.clone());
                }
            }
        }
        for files in dir_to_files.values_mut() {
            files.sort();
            files.dedup();
        }

        let mut mod_dep_sets: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for cap in &ws.snapshot.files {
            if !cap.logical_path.ends_with(".go") {
                continue;
            }
            let Ok(src) = std::str::from_utf8(&cap.bytes) else {
                continue;
            };
            let owner_mod = file_to_mod.get(cap.logical_path.as_str()).copied();
            let from_id = owner_mod
                .map(str::to_owned)
                .unwrap_or_else(|| format!("file:{}", cap.logical_path));
            for imp in abi::extract_go_imports(src) {
                let local_dir = if !mod_path.is_empty() && imp == mod_path {
                    Some(".".to_owned())
                } else if !mod_path.is_empty() {
                    imp.strip_prefix(mod_path)
                        .and_then(|rest| rest.strip_prefix('/'))
                        .map(str::to_owned)
                } else {
                    None
                };
                if let Some(rel_dir) = local_dir {
                    if let Some(target_mod) = dir_to_mod.get(&rel_dir) {
                        if let Some(om) = owner_mod {
                            if om != target_mod.as_str() {
                                mod_dep_sets
                                    .entry(om.to_owned())
                                    .or_default()
                                    .insert(target_mod.clone());
                            }
                        }
                        edges.insert(FrontendGraphEdge {
                            from: from_id.clone(),
                            to: target_mod.clone(),
                            kind: "imports",
                            source: None,
                        });
                        continue;
                    }
                }
                let node_id = format!("go_pkg:{imp}");
                nodes.insert(FrontendGraphNode {
                    id: node_id.clone(),
                    kind: "import",
                    label: imp,
                    path: None,
                    module_id: owner_mod.map(str::to_owned),
                });
                edges.insert(FrontendGraphEdge {
                    from: from_id.clone(),
                    to: node_id,
                    kind: "import",
                    source: None,
                });
            }
        }

        for (mid, deps) in mod_dep_sets {
            module_deps.insert(mid, deps.into_iter().collect());
        }

        Ok(FrontendDependencyGraph {
            extra_nodes: nodes.into_iter().collect(),
            extra_edges: edges.into_iter().collect(),
            module_deps,
        })
    }
}

impl DiagnosticCatalog for GoBridgeFrontend {
    fn explain_rules(&self) -> Vec<ExplainRule> {
        diagnostics::go_bridge_explain_rules()
    }

    fn build_suggestion(
        &self,
        diagnostic: &Diagnostic,
        snapshot: &Snapshot,
    ) -> Option<DiagnosticSuggestion> {
        diagnostics::build_go_bridge_suggestion(diagnostic, snapshot)
    }
}

impl UpstreamBridge for GoBridgeFrontend {
    fn compile_bridge(&self, ctx: &BridgeCompileContext<'_>) -> BridgeCompileOutput {
        compiler::compile_go_bridge(ctx)
    }
}

impl LanguageFrontend for GoBridgeFrontend {
    fn as_upstream_bridge(&self) -> Option<&dyn UpstreamBridge> {
        Some(self)
    }
}

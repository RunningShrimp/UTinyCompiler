//! Unified Go frontend adapter (`go` canonical language with `--std` support
//! for `go1.22` and `go1.27`, plus Strategy A aliases `go1/0.2`, `go1/0.3`,
//! and `go1.27/0.4`).

use std::collections::{BTreeMap, BTreeSet};

use utiny_base::diagnostic::{
    Applicability, Diagnostic, DiagnosticSuggestion, SourceSpan, SuggestionBuilder,
};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::diagnostic_explain::ExplainRule;
use utiny_base::source::Snapshot;
use utiny_base::workspace_model::{
    EntrySignaturePolicy, IrVersion, ModuleSnapshot, ProfileDescriptor, TARGET_NATIVE,
    WorkspaceSnapshot,
};
use utiny_frontend_spi::facts::AnalysisFacts;
use utiny_frontend_spi::profiles::{GO1_27_V4_PROFILE, GO1_PROFILE, LANG_GO};
use utiny_frontend_spi::spi::{
    CompilationMode, DiagnosticCatalog, FrontendDependencyGraph, FrontendGraphEdge,
    FrontendGraphNode, FrontendMetadata, FrontendProgram, FrontendProjectOutput,
    FrontendUnitOutput, LanguageFrontend, ProjectCompileContext, ProjectCompiler, UnitCacheInput,
    UnitCompileContext, UnitCompiler, UnitGranularity, WorkspaceDiscoverer,
};
use utiny_frontend_spi::{BodyCacheV2, LexCache};

use crate::compile_go_unit_fn::compile_go_unit;
use crate::compile_go_unit_key::prepare_go_unit_key;
use crate::go1;

pub struct GoFrontend;

pub type Go1V2Frontend = GoFrontend;
pub type Go1V3Frontend = GoFrontend;
pub type Go127V4Frontend = GoFrontend;

fn is_legacy_go02(ws: &WorkspaceSnapshot) -> bool {
    ws.language_standard.is_none()
        && ws.modules.len() == 1
        && ws.modules[0].language_profile == GO1_PROFILE
}

fn resolve_go_std(ws: &WorkspaceSnapshot) -> Option<go1::GoStandardMode> {
    if let Some(std_flag) = ws.language_standard.as_deref() {
        return match std_flag {
            "go1.27" | "go127" => Some(go1::GoStandardMode::Go1_27),
            _ => Some(go1::GoStandardMode::Go1_22),
        };
    }
    if is_legacy_go02(ws) {
        return None;
    }
    let profile = ws
        .modules
        .first()
        .map(|m| m.language_profile.as_str())
        .unwrap_or(LANG_GO);
    if profile == GO1_27_V4_PROFILE {
        Some(go1::GoStandardMode::Go1_27)
    } else {
        Some(go1::GoStandardMode::Go1_22)
    }
}

impl FrontendMetadata for GoFrontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: LANG_GO.to_owned(),
            language_family: LANG_GO.to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: true,
            header_extensions: Vec::new(),
            source_extensions: vec![".go".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::ModularV2
    }

    fn unit_granularity(&self) -> UnitGranularity {
        UnitGranularity::PerModule
    }

    fn supports_modular_workspace(&self, ws: &WorkspaceSnapshot) -> bool {
        if is_legacy_go02(ws) || resolve_go_std(ws) == Some(go1::GoStandardMode::Go1_27) {
            return false;
        }
        let mod_nodes: BTreeSet<&str> = ws.modules.iter().map(|m| m.module_id.as_str()).collect();
        let (headers, _bag) = go1::packages::scan_workspace_go_packages_bag(ws, Default::default());
        headers.iter().all(|(mid, hdr)| {
            hdr.imports
                .iter()
                .all(|imp| !mod_nodes.contains(imp.path.as_str()) || imp.path == *mid)
        })
    }
}

impl WorkspaceDiscoverer for GoFrontend {
    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        extract_go1_dependencies(ws)
    }
}

impl ProjectCompiler for GoFrontend {
    fn compile_project(&self, ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
        match resolve_go_std(ctx.workspace) {
            Some(std_mode) => compile_go_workspace_project(ctx, std_mode),
            None => compile_go_single_project(ctx),
        }
    }
}

impl UnitCompiler for GoFrontend {
    fn prepare_unit_key(
        &self,
        ws: &WorkspaceSnapshot,
        module: &ModuleSnapshot,
        dep_interfaces: &BTreeMap<String, String>,
    ) -> Result<UnitCacheInput, DiagnosticBag> {
        prepare_go_unit_key(ws, module, dep_interfaces)
    }

    fn compile_unit(&self, ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
        compile_go_unit(ctx)
    }
}

impl DiagnosticCatalog for GoFrontend {
    fn explain_rules(&self) -> Vec<ExplainRule> {
        Vec::new()
    }

    fn build_suggestion(
        &self,
        diagnostic: &Diagnostic,
        snapshot: &Snapshot,
    ) -> Option<DiagnosticSuggestion> {
        build_go1_v3_suggestion(diagnostic, snapshot)
    }
}

impl LanguageFrontend for GoFrontend {
    fn as_unit_compiler(&self) -> Option<&dyn UnitCompiler> {
        Some(self)
    }

    fn as_project_compiler(&self) -> Option<&dyn ProjectCompiler> {
        Some(self)
    }
}

fn compile_go_single_project(ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
    let mut facts = AnalysisFacts::default();
    let (prog, bag) = go1::compile_with_cache_bag(
        &ctx.workspace.snapshot.files,
        ctx.target,
        ctx.snapshot_id,
        ctx.require_entry,
        ctx.collect_facts.then_some(&mut facts),
        ctx.lex_cache
            .as_mut()
            .map(|c| &mut **c as &mut dyn LexCache),
        ctx.body_cache_v2
            .as_mut()
            .map(|c| &mut **c as &mut dyn BodyCacheV2),
        ctx.limits,
    );
    FrontendProjectOutput {
        program: prog.map_or(FrontendProgram::None, FrontendProgram::V2),
        facts,
        diagnostics: bag,
        package_interfaces: BTreeMap::new(),
    }
}

fn compile_go_workspace_project(
    ctx: &mut ProjectCompileContext<'_>,
    mode: go1::GoStandardMode,
) -> FrontendProjectOutput {
    let mut facts = AnalysisFacts::default();
    let (plan_opt, mut bag) = go1::packages::prepare_multi_package_go1_bag(
        ctx.workspace,
        ctx.workspace.stdlib,
        ctx.limits,
    );
    let Some(plan) = plan_opt else {
        return FrontendProjectOutput {
            program: FrontendProgram::None,
            facts,
            diagnostics: bag,
            package_interfaces: BTreeMap::new(),
        };
    };

    if let Some(body_cache) = ctx.body_cache_v2.as_deref_mut() {
        body_cache.register_synthetic_files(&plan.merged_files);
    }
    let (prog, mut compile_bag) = go1::compile_merged_workspace_with_mode_bag(
        &plan.merged_files,
        ctx.target,
        ctx.snapshot_id,
        ctx.require_entry,
        ctx.collect_facts.then_some(&mut facts),
        ctx.lex_cache
            .as_mut()
            .map(|c| &mut **c as &mut dyn LexCache),
        ctx.body_cache_v2
            .as_mut()
            .map(|c| &mut **c as &mut dyn BodyCacheV2),
        mode,
        ctx.limits,
    );

    if !plan.span_maps.is_empty() {
        compile_bag.map_diagnostics(|d| {
            go1::packages::remap_diagnostic_spans(d, &plan.span_maps);
        });
    }
    bag.merge(compile_bag);

    FrontendProjectOutput {
        program: prog.map_or(FrontendProgram::None, FrontendProgram::V2),
        facts,
        diagnostics: bag,
        package_interfaces: plan.package_interfaces,
    }
}

fn extract_go1_dependencies(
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

fn is_go_convertible_numeric(name: &str) -> bool {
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

fn build_go1_v3_suggestion(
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

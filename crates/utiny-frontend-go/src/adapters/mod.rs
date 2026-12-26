//! Built-in Go frontend adapters (`go1/0.2`, `go1/0.3`, `go1.27/0.4`)
//! unified behind parameterized helpers (`SPEC-SPI-001`, `ADR-014`).

use crate::compile_go_unit_fn::compile_go_unit;
use crate::compile_go_unit_key::prepare_go_unit_key;
use crate::go1;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use utiny_core::diagnostic::{
    Applicability, Diagnostic, DiagnosticResult, DiagnosticSuggestion, SourceSpan,
    SuggestionBuilder,
};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_core::project::{
    EntrySignaturePolicy, GO1_27_V4_PROFILE, GO1_PROFILE, GO1_V3_PROFILE, IrVersion,
    ProfileDescriptor, ProjectInput, TARGET_NATIVE,
};
use utiny_core::source::Snapshot;
use utiny_core::workspace::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_frontend_spi::facts::AnalysisFacts;
use utiny_frontend_spi::spi::{
    CompilationMode, FrontendDependencyGraph, FrontendGraphEdge, FrontendGraphNode,
    FrontendProgram, FrontendProjectOutput, FrontendUnitOutput, LanguageFrontend,
    ProjectCompileContext, UnitCacheInput, UnitCompileContext, UnitGranularity,
};
use utiny_frontend_spi::{BodyCacheV2, LexCache};

pub struct Go1V2Frontend;
pub struct Go1V3Frontend;
pub struct Go127V4Frontend;

struct GoAdapterConfig {
    profile: &'static str,
    mode: CompilationMode,
    workspace_manifest: bool,
    discover_go_mod: bool,
    stdlib: bool,
    parallel_modules: bool,
    std_mode: Option<go1::GoStandardMode>,
    suggest_conversions: bool,
    extra_v3_explain: bool,
}

const GO1_V2_CFG: GoAdapterConfig = GoAdapterConfig {
    profile: GO1_PROFILE,
    mode: CompilationMode::WholeProjectV2,
    workspace_manifest: false,
    discover_go_mod: false,
    stdlib: false,
    parallel_modules: false,
    std_mode: None,
    suggest_conversions: false,
    extra_v3_explain: false,
};

const GO1_V3_CFG: GoAdapterConfig = GoAdapterConfig {
    profile: GO1_V3_PROFILE,
    mode: CompilationMode::ModularV2,
    workspace_manifest: true,
    discover_go_mod: true,
    stdlib: true,
    parallel_modules: true,
    std_mode: Some(go1::GoStandardMode::Go1_22),
    suggest_conversions: true,
    extra_v3_explain: true,
};

const GO1_27_V4_CFG: GoAdapterConfig = GoAdapterConfig {
    profile: GO1_27_V4_PROFILE,
    mode: CompilationMode::WholeProjectV2,
    workspace_manifest: true,
    discover_go_mod: false,
    stdlib: true,
    parallel_modules: true,
    std_mode: Some(go1::GoStandardMode::Go1_27),
    suggest_conversions: true,
    extra_v3_explain: false,
};

macro_rules! impl_go_frontend {
    ($ty:ident, $cfg:expr) => {
        impl LanguageFrontend for $ty {
            fn descriptor(&self) -> ProfileDescriptor {
                go_descriptor(&$cfg)
            }

            fn compilation_mode(&self) -> CompilationMode {
                $cfg.mode
            }

            fn discover_workspace(&self, root: &Path) -> Option<DiagnosticResult<ProjectInput>> {
                if !$cfg.discover_go_mod {
                    return None;
                }
                let gomod = root.join("go.mod");
                gomod
                    .is_file()
                    .then(|| ProjectInput::from_go_mod_root(root.to_path_buf()))
            }

            fn extract_dependencies(
                &self,
                ws: &WorkspaceSnapshot,
            ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
                extract_go1_dependencies(ws)
            }

            fn compile_project(
                &self,
                ctx: &mut ProjectCompileContext<'_>,
            ) -> FrontendProjectOutput {
                match $cfg.std_mode {
                    Some(std_mode) => compile_go_workspace_project(ctx, std_mode),
                    None => compile_go_single_project(ctx),
                }
            }

            fn unit_granularity(&self) -> UnitGranularity {
                UnitGranularity::PerModule
            }

            fn supports_modular_workspace(&self, ws: &WorkspaceSnapshot) -> bool {
                if $cfg.mode != CompilationMode::ModularV2 {
                    return false;
                }
                let mod_nodes: BTreeSet<&str> =
                    ws.modules.iter().map(|m| m.module_id.as_str()).collect();
                let (headers, _bag) =
                    go1::packages::scan_workspace_go_packages_bag(ws, Default::default());
                headers.iter().all(|(mid, hdr)| {
                    hdr.imports
                        .iter()
                        .all(|imp| !mod_nodes.contains(imp.path.as_str()) || imp.path == *mid)
                })
            }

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

            fn explain_rules(&self) -> Vec<ExplainRule> {
                go1_explain_rules_for($cfg.profile, $cfg.extra_v3_explain)
            }

            fn build_suggestion(
                &self,
                diagnostic: &Diagnostic,
                snapshot: &Snapshot,
            ) -> Option<DiagnosticSuggestion> {
                if $cfg.suggest_conversions {
                    build_go1_v3_suggestion(diagnostic, snapshot)
                } else {
                    None
                }
            }
        }
    };
}

impl_go_frontend!(Go1V2Frontend, GO1_V2_CFG);
impl_go_frontend!(Go1V3Frontend, GO1_V3_CFG);
impl_go_frontend!(Go127V4Frontend, GO1_27_V4_CFG);

fn go_descriptor(cfg: &GoAdapterConfig) -> ProfileDescriptor {
    ProfileDescriptor {
        profile: cfg.profile.to_owned(),
        language_family: "go".to_owned(),
        target: TARGET_NATIVE.to_owned(),
        ir_version: IrVersion::V2,
        supports_workspace_manifest: cfg.workspace_manifest,
        allow_inserted_lex_spans: true,
        header_extensions: Vec::new(),
        source_extensions: vec![".go".to_owned()],
        entry_policy: EntrySignaturePolicy::UnitReturn,
        supports_stdlib: cfg.stdlib,
        supports_parallel_modules: cfg.parallel_modules,
        supports_multi_error_recovery: true,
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

fn go1_explain_rules_for(profile: &str, extra_v3: bool) -> Vec<ExplainRule> {
    let mut rules = vec![
        ExplainRule {
            explain_id: "type.assign.exact".to_owned(),
            code: "E-TYPE-ASSIGN".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Go requires exact type equality on assignment".to_owned(),
            rule: "go1 requires exact type equality on assignment and performs no implicit numeric conversion".to_owned(),
            applicable_profiles: vec![profile.to_owned()],
            examples: vec![ExplainExample {
                bad: "var a int32 = 1; var b float32 = a".to_owned(),
                good: "var a int32 = 1; var b float32 = float32(a)".to_owned(),
                note: None,
            }],
        },
        ExplainRule {
            explain_id: "E-TYPE-ASSIGN".to_owned(),
            code: "E-TYPE-ASSIGN".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Go assignment type mismatch".to_owned(),
            rule: "go1 requires exact type equality on assignment and performs no implicit numeric conversion".to_owned(),
            applicable_profiles: vec![profile.to_owned()],
            examples: vec![ExplainExample {
                bad: "var a int32 = 1; var b float32 = a".to_owned(),
                good: "var a int32 = 1; var b float32 = float32(a)".to_owned(),
                note: None,
            }],
        },
        ExplainRule {
            explain_id: "type.argument.exact".to_owned(),
            code: "E-TYPE-ARGUMENT".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Go call argument type mismatch".to_owned(),
            rule: "argument types must exactly match parameter types in Go".to_owned(),
            applicable_profiles: vec![profile.to_owned()],
            examples: Vec::new(),
        },
        ExplainRule {
            explain_id: "E-TYPE-ARGUMENT".to_owned(),
            code: "E-TYPE-ARGUMENT".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Go call argument type mismatch".to_owned(),
            rule: "argument types must exactly match parameter types in Go".to_owned(),
            applicable_profiles: vec![profile.to_owned()],
            examples: Vec::new(),
        },
        ExplainRule {
            explain_id: "type.conversion.go_explicit".to_owned(),
            code: "E-TYPE-CONVERSION".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Go explicit conversion rule".to_owned(),
            rule: "explicit Go conversions T(x) are supported between numeric types and complex widths; bool cannot convert to numeric".to_owned(),
            applicable_profiles: vec![profile.to_owned()],
            examples: vec![ExplainExample {
                bad: "var b bool = true; var x int = int(b)".to_owned(),
                good: "var x int = 1".to_owned(),
                note: None,
            }],
        },
    ];
    if extra_v3 {
        rules.extend([
            ExplainRule {
                explain_id: "E-IMPORT-UNEXPORTED".to_owned(),
                code: "E-IMPORT-UNEXPORTED".to_owned(),
                category: "user_source".to_owned(),
                stage: "type_check".to_owned(),
                summary: "Cannot reference unexported Go package symbol".to_owned(),
                rule: "cross-package references in Go must start with an ASCII uppercase letter"
                    .to_owned(),
                applicable_profiles: vec![profile.to_owned()],
                examples: Vec::new(),
            },
            ExplainRule {
                explain_id: "E-DEP-CYCLE".to_owned(),
                code: "E-DEP-CYCLE".to_owned(),
                category: "user_source".to_owned(),
                stage: "import".to_owned(),
                summary: "Circular package import cycle".to_owned(),
                rule: "Go packages must form an acyclic dependency graph".to_owned(),
                applicable_profiles: vec![profile.to_owned()],
                examples: Vec::new(),
            },
        ]);
    }
    rules
}

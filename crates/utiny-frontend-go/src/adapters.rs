//! Built-in Go frontend adapters (`go0/0.1`, `go1/0.2`, `go1/0.3`, `go1.27/0.4`) and their workspace helpers (`SPEC-SPI-001`, `ADR-014`).
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use utiny_core::diagnostic::{
    Applicability, Diagnostic, DiagnosticResult, DiagnosticSuggestion, SourceSpan,
    SuggestionBuilder,
};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_core::project::{
    EntrySignaturePolicy, GO0_PROFILE, GO1_27_V4_PROFILE, GO1_PROFILE, GO1_V3_PROFILE, IrVersion,
    ProfileDescriptor, ProjectInput, TARGET, TARGET_VM64_V2,
};
use utiny_core::source::Snapshot;
use utiny_core::workspace::WorkspaceSnapshot;

use crate::go0;
use crate::go1;
use utiny_frontend_spi::facts::AnalysisFacts;
use utiny_frontend_spi::graph::empty_module_deps;
use utiny_frontend_spi::spi::{
    CompilationMode, FrontendDependencyGraph, FrontendGraphEdge, FrontendGraphNode,
    FrontendProgram, FrontendProjectOutput, LanguageFrontend, ProjectCompileContext,
};
use utiny_frontend_spi::{BodyCache, BodyCacheV2, LexCache};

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

    fn explain_rules(&self) -> Vec<ExplainRule> {
        go1_explain_rules(GO1_PROFILE)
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

// ============================================================================
// 6. Go1V3Frontend (`go1/0.3`)
// ============================================================================

pub struct Go1V3Frontend;

impl LanguageFrontend for Go1V3Frontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: GO1_V3_PROFILE.to_owned(),
            language_family: "go".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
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
        CompilationMode::WholeProjectV2
    }

    fn discover_workspace(&self, root: &Path) -> Option<DiagnosticResult<ProjectInput>> {
        let gomod = root.join("go.mod");
        if gomod.is_file() {
            Some(ProjectInput::from_go_mod_root(root.to_path_buf()))
        } else {
            None
        }
    }

    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        extract_go1_dependencies(ws)
    }

    fn compile_project(&self, ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
        compile_go_workspace_project(ctx, go1::GoStandardMode::Go1_22)
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        let mut rules = go1_explain_rules(GO1_V3_PROFILE);
        rules.extend([
            ExplainRule {
                explain_id: "E-IMPORT-UNEXPORTED".to_owned(),
                code: "E-IMPORT-UNEXPORTED".to_owned(),
                category: "user_source".to_owned(),
                stage: "type_check".to_owned(),
                summary: "Cannot reference unexported Go package symbol".to_owned(),
                rule: "cross-package references in Go must start with an ASCII uppercase letter"
                    .to_owned(),
                applicable_profiles: vec![GO1_V3_PROFILE.to_owned()],
                examples: Vec::new(),
            },
            ExplainRule {
                explain_id: "E-DEP-CYCLE".to_owned(),
                code: "E-DEP-CYCLE".to_owned(),
                category: "user_source".to_owned(),
                stage: "import".to_owned(),
                summary: "Circular package import cycle".to_owned(),
                rule: "Go packages must form an acyclic dependency graph".to_owned(),
                applicable_profiles: vec![GO1_V3_PROFILE.to_owned()],
                examples: Vec::new(),
            },
        ]);
        rules
    }

    fn build_suggestion(
        &self,
        diagnostic: &Diagnostic,
        snapshot: &Snapshot,
    ) -> Option<DiagnosticSuggestion> {
        build_go1_v3_suggestion(diagnostic, snapshot)
    }
}

// ============================================================================
// 8. Go127V4Frontend (`go1.27/0.4` — Go 1.27 Specification)
// ============================================================================

pub struct Go127V4Frontend;

impl LanguageFrontend for Go127V4Frontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: GO1_27_V4_PROFILE.to_owned(),
            language_family: "go".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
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
        CompilationMode::WholeProjectV2
    }

    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        extract_go1_dependencies(ws)
    }

    fn compile_project(&self, ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
        compile_go_workspace_project(ctx, go1::GoStandardMode::Go1_27)
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        go1_explain_rules(GO1_27_V4_PROFILE)
    }

    fn build_suggestion(
        &self,
        diagnostic: &Diagnostic,
        snapshot: &Snapshot,
    ) -> Option<DiagnosticSuggestion> {
        build_go1_v3_suggestion(diagnostic, snapshot)
    }
}

fn go1_explain_rules(profile: &str) -> Vec<ExplainRule> {
    vec![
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
    ]
}

use super::*;

use crate::compile_go_unit_fn::compile_go_unit;
use crate::compile_go_unit_key::prepare_go_unit_key;

pub(super) fn compile_go_workspace_project(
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
        // P3.2d: go1/0.3 modules compile as self-contained ModularV2 units,
        // which is what unlocks mixed-language (C + go) workspaces.
        CompilationMode::ModularV2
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

    fn unit_granularity(&self) -> UnitGranularity {
        // One self-contained package per workspace module (SPEC-ABI-001 11.2:
        // cross-package references into other workspace modules are out of
        // scope for utiny.abi.v1 mixed workspaces).
        UnitGranularity::PerModule
    }

    fn supports_modular_workspace(&self, ws: &WorkspaceSnapshot) -> bool {
        // A go1 unit resolves imports inside its own sub-workspace, so any
        // workspace-internal import that reaches another module keeps the
        // whole-project pipeline; the unit path stays for self-contained
        // packages (single-module workspaces, mixed C+go library modules).
        let mod_nodes: BTreeSet<&str> = ws.modules.iter().map(|m| m.module_id.as_str()).collect();
        let (headers, _bag) = go1::packages::scan_workspace_go_packages_bag(ws, Default::default());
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

pub(super) fn go1_explain_rules(profile: &str) -> Vec<ExplainRule> {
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

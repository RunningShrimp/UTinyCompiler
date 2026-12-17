use super::*;

// ============================================================================
// 9. AsmCppFrontend (`asm-cpp/0.1` — preprocess-only assembly, FEAT-F-04)
// ============================================================================
// User rulings 2026-12-16: `.S` sources must not bypass utiny on the way to
// the downstream assembler, and the asm preprocessing pipeline is approved.
// The frontend stage runs utiny's C preprocessor over every `.S` translation
// unit (`#include`, `#define`, conditional compilation, macro expansion) and
// hands the verified text downstream as an opaque `AsmUnitV2`; it never parses
// assembly syntax and never lowers it to functions. The `asm-emit` backend
// assembles the text through the `ToolchainDriver` (stage 2).

use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_frontend_cpreproc::{CStandardMode, preprocess_unit_with_mode_and_forced};
use utiny_ir::v2::{AsmUnitV2, ProgramIrV2, TypeTable};

pub struct AsmCppFrontend;

impl LanguageFrontend for AsmCppFrontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: ASM_CPP_PROFILE.to_owned(),
            language_family: "asm".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            // Quoted includes of assembly fragments (`verify_cpu.S`, `.inc`)
            // resolve includer-dir-first only when captured like `.h` headers.
            header_extensions: vec![".h".to_owned(), ".S".to_owned(), ".inc".to_owned()],
            source_extensions: vec![".S".to_owned()],
            entry_policy: EntrySignaturePolicy::AsmUnit,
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
        _ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        // The preprocessed units are opaque text: the graph carries no
        // language-level edges beyond the workspace's own file nodes.
        Ok(FrontendDependencyGraph::default())
    }

    fn compile_project(&self, ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
        let ws = ctx.workspace;
        let mut bag = DiagnosticBag::new(ctx.limits);
        let mut headers: BTreeMap<String, String> = BTreeMap::new();
        for h in &ws.headers {
            if let Ok(text) = std::str::from_utf8(&h.bytes) {
                headers.insert(h.logical_path.clone(), text.to_owned());
            }
        }
        let mut units: Vec<AsmUnitV2> = Vec::new();
        for module in &ws.modules {
            // Module-level defines/include_dirs refine the workspace set
            // (same precedence as the C11 frontends).
            let mut defines = ws.defines.clone();
            defines.extend(module.defines.clone());
            let mut include_dirs = ws.include_dirs.clone();
            include_dirs.extend(module.include_dirs.clone());
            for file in &module.files {
                let Some(captured) = ws.snapshot.files.iter().find(|f| f.logical_path == *file)
                else {
                    continue;
                };
                if !file.ends_with(".S") {
                    bag.push_boxed(Diagnostic::project_config(
                        "E-ASM-EXTENSION",
                        format!(
                            "asm-cpp/0.1 only preprocesses `.S` sources; `{file}` is not a `.S` file"
                        ),
                        "plain `.s` sources are assembled without preprocessing and stay out of scope; rename to `.S` or pick a matching profile",
                    ));
                    continue;
                }
                let Ok(source) = std::str::from_utf8(&captured.bytes) else {
                    bag.push_boxed(Diagnostic::project_config(
                        "E-PROJECT-READ-FILE",
                        format!("source file {file} is not valid UTF-8"),
                        "asm-cpp sources must be UTF-8 text",
                    ));
                    continue;
                };
                match preprocess_unit_with_mode_and_forced(
                    file,
                    source,
                    &headers,
                    &include_dirs,
                    &defines,
                    CStandardMode::AsmCpp,
                    &ws.forced_includes,
                ) {
                    Ok(pp) => units.push(AsmUnitV2::new(file.clone(), pp.expanded)),
                    Err(diag) => bag.push_boxed(diag),
                }
            }
        }
        let program = if bag.has_errors() || !ctx.require_entry {
            None
        } else {
            Some(build_asm_unit_program(ctx, units))
        };
        FrontendProjectOutput {
            program: program.map_or(FrontendProgram::None, FrontendProgram::V2),
            facts: AnalysisFacts::default(),
            diagnostics: bag,
            package_interfaces: BTreeMap::new(),
        }
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        vec![
            ExplainRule {
                explain_id: "E-ASM-EXTENSION".to_owned(),
                code: "E-ASM-EXTENSION".to_owned(),
                category: "project_config".to_owned(),
                stage: "preprocess".to_owned(),
                summary: "asm-cpp/0.1 only preprocesses `.S` sources".to_owned(),
                rule: "the `asm-cpp/0.1` pipeline runs utiny's C preprocessor over GNU-style `.S` units and assembles the text downstream; plain `.s` sources skip preprocessing and are refused here so they can never silently bypass utiny".to_owned(),
                applicable_profiles: vec![ASM_CPP_PROFILE.to_owned()],
                examples: vec![ExplainExample {
                    bad: "{\"files\":[\"copy_page.s\"]}  # lowercase .s under asm-cpp/0.1".to_owned(),
                    good: "{\"files\":[\"copy_page.S\"]}  # .S always goes through utiny preprocessing".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-PP-INCLUDE-NOT-FOUND".to_owned(),
                code: "E-PP-INCLUDE-NOT-FOUND".to_owned(),
                category: "user_source".to_owned(),
                stage: "preprocess".to_owned(),
                summary: "C preprocessor header file not found".to_owned(),
                rule: "#include target must exist relative to the including file, in configured include_dirs, or in the captured header set".to_owned(),
                applicable_profiles: vec![ASM_CPP_PROFILE.to_owned()],
                examples: Vec::new(),
            },
        ]
    }
}

/// Assembles the verified program for the `asm-cpp/0.1` pipeline: an empty
/// function table plus the preprocessed units. The digest pair matches the
/// empty `TypeTable`, and whole-program verification (`E-IR-ASM-UNIT`) pins
/// the shape and the per-unit text digests.
fn build_asm_unit_program(ctx: &ProjectCompileContext<'_>, units: Vec<AsmUnitV2>) -> ProgramIrV2 {
    let table = TypeTable::new_v2();
    ProgramIrV2 {
        target: ctx.target.to_owned(),
        snapshot_id: ctx.snapshot_id.to_owned(),
        data_model_version: DATA_MODEL_VERSION.to_owned(),
        type_rules_version: TYPE_RULES_VERSION.to_owned(),
        numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
        type_table_digest: table.digest(),
        aggregate_layout_digest: table.aggregate_layout_digest(),
        type_table: table,
        functions: Vec::new(),
        itables: Vec::new(),
        extern_imports: Vec::new(),
        exports: Default::default(),
        lazy_functions: BTreeMap::new(),
        asm_units: units,
    }
}

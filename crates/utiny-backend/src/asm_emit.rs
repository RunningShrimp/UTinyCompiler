//! The `asm-emit` backend (`asm-cpp/0.1`, FEAT-F-04, user ruling 2026-12-16).
//!
//! Stage 2 of the preprocess-only assembly pipeline: it forwards the verified
//! preprocessed `.S` text verbatim (`--emit asm`, the audit form) or hands it
//! to the `ToolchainDriver` assembler command (`--emit obj`). It never parses,
//! lowers or interprets assembly — the text is opaque, exactly as the
//! frontend's preprocessor produced it.

use utiny_core::diagnostic::DiagnosticResult;
use utiny_core::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_ir::v2::{AsmUnitV2, VerifiedIrV2, VerifiedModuleIrV2};

use crate::spi::{
    BackendDescriptor, CodegenBackend, CodegenOptions, CodegenOutput, EmitKind,
    native_codegen_error,
};

/// Stage-1 audit header prefixed to `--emit asm` text: names the utiny
/// preprocessing stage and the downstream assembly stage (TEST-ASM-CPP-16).
/// GNU as treats `/* … */` as a comment, so the header never changes the
/// assembled object.
pub const ASM_AUDIT_HEADER: &str = "\
/* utiny asm-cpp/0.1 stage-1 output: preprocessed by the utiny frontend; \
assembled downstream by the asm-emit backend via the toolchain driver. */\n";

/// The downstream assembler backend for preprocessed `.S` units.
pub struct AsmEmitBackend;

static ASM_EMIT_EMITS: &[EmitKind] = &[EmitKind::Asm, EmitKind::Object];

/// Concatenates the units' preprocessed texts in workspace order, separated by
/// blank lines. No re-formatting: the bytes below the header are the frontend
/// output.
fn join_units(units: &[AsmUnitV2]) -> String {
    let mut text = ASM_AUDIT_HEADER.to_owned();
    for unit in units {
        text.push_str(&unit.text);
        if !unit.text.ends_with('\n') {
            text.push('\n');
        }
    }
    text
}

fn asm_module_refusal() -> Box<utiny_core::diagnostic::Diagnostic> {
    native_codegen_error(
        "E-NATIVE-ASM-MODULE",
        "backend `asm-emit` requires an asm-cpp program carrying preprocessed assembly units",
        "select `--backend asm-emit` with an `asm-cpp/0.1` manifest, or another backend for IR-language programs",
    )
}

impl CodegenBackend for AsmEmitBackend {
    fn descriptor(&self) -> BackendDescriptor {
        BackendDescriptor {
            backend_id: "asm-emit",
            backend_family: "asm",
            supported_emits: ASM_EMIT_EMITS,
            requires_toolchain: true,
        }
    }

    fn text_emit(&self) -> EmitKind {
        EmitKind::Asm
    }

    fn compile_module_ir(
        &self,
        module: &VerifiedModuleIrV2,
        emit: EmitKind,
        _opts: &CodegenOptions,
    ) -> DiagnosticResult<CodegenOutput> {
        let m = module.module();
        if m.asm_units.is_empty() {
            return Err(asm_module_refusal());
        }
        match emit {
            EmitKind::Asm => Ok(CodegenOutput::new(
                "asm-emit",
                emit,
                join_units(&m.asm_units),
            )),
            other => Err(native_codegen_error(
                "E-NATIVE-EMIT-UNSUPPORTED",
                format!(
                    "backend `asm-emit` cannot emit `{}` from a single module; use `--emit asm` or `--emit obj`",
                    other.as_str()
                ),
                "assemble whole asm-cpp programs with `utiny build --target native --backend asm-emit`",
            )),
        }
    }

    fn compile_program_ir(
        &self,
        program: &VerifiedIrV2,
        emit: EmitKind,
        _opts: &CodegenOptions,
    ) -> DiagnosticResult<CodegenOutput> {
        if program.program().asm_units.is_empty() {
            return Err(asm_module_refusal());
        }
        match emit {
            EmitKind::Asm => Ok(CodegenOutput::new(
                "asm-emit",
                emit,
                join_units(&program.program().asm_units),
            )),
            EmitKind::Object => {
                let mut out =
                    CodegenOutput::new("asm-emit", emit, join_units(&program.program().asm_units));
                out.warnings
                    .push("object bytes are produced by `ToolchainDriver`, not the SPI".to_owned());
                Ok(out)
            }
            other => Err(native_codegen_error(
                "E-NATIVE-EMIT-UNSUPPORTED",
                format!(
                    "backend `asm-emit` emit form `{}` is not supported; the pipeline assembles one object per program",
                    other.as_str()
                ),
                "use `--emit asm` for the audited text or `--emit obj` for the relocatable object",
            )),
        }
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        vec![
            ExplainRule {
                explain_id: "E-NATIVE-ASM-MODULE".to_owned(),
                code: "E-NATIVE-ASM-MODULE".to_owned(),
                category: "project_config".to_owned(),
                stage: "project_input".to_owned(),
                summary: "Preprocess-only assembly modules are only consumable by `asm-emit`".to_owned(),
                rule: "asm-cpp/0.1 modules carry opaque preprocessed assembly text; assembly cannot be lowered to IR, so the `llvm-ir` and `c11-emit` backends refuse it and only `asm-emit` can assemble it downstream".to_owned(),
                applicable_profiles: vec!["*".to_owned()],
                examples: vec![ExplainExample {
                    bad: "utiny build --target native --backend llvm-ir  # on an asm-cpp/0.1 project".to_owned(),
                    good: "utiny build --target native --backend asm-emit --emit obj".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "W-ASM-STAGES".to_owned(),
                code: "W-ASM-STAGES".to_owned(),
                category: "project_config".to_owned(),
                stage: "codegen".to_owned(),
                summary: "Two-stage audit note for the asm-cpp pipeline".to_owned(),
                rule: "stage 1 is utiny's preprocessor (the `--emit asm` text); stage 2 is the downstream assembler invoked through the toolchain driver (the `.o` bytes); the audit header in the emitted text names both".to_owned(),
                applicable_profiles: vec!["asm-cpp/0.1".to_owned()],
                examples: vec![ExplainExample {
                    bad: "treating the `.o` as utiny output: utiny never emits assembly bytes itself".to_owned(),
                    good: "utiny build --target native --backend asm-emit --emit asm  # inspect stage-1 text first".to_owned(),
                    note: None,
                }],
            },
        ]
    }
}

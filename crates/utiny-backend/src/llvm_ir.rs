//! Core `llvm-ir` backend (`SPEC-NATIVE-001` AC-NATIVE-01/04).
//!
//! Delegates emission to `crate::codegen` (full C-family coverage with
//! deterministic traps, DWARF line tables and closure trampolines).

use utiny_core::diagnostic::DiagnosticResult;
use utiny_core::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_ir::v2::{VerifiedIrV2, VerifiedModuleIrV2};

use crate::codegen;
use crate::spi::{
    BackendDescriptor, CodegenBackend, CodegenOptions, CodegenOutput, EmitKind,
    native_codegen_error,
};

/// Core LLVM IR backend (`.ll` text emission + toolchain object compilation).
pub struct LlvmIrBackend;

/// Structured refusal for preprocessed-assembly programs reaching an
/// IR-language backend (`FEAT-F-04`, explains as `E-NATIVE-ASM-MODULE`).
fn asm_units_refusal(backend_id: &str) -> Box<utiny_core::diagnostic::Diagnostic> {
    native_codegen_error(
        "E-NATIVE-ASM-MODULE",
        format!(
            "backend `{backend_id}` cannot lower asm-cpp modules: preprocessed assembly is not representable in IR"
        ),
        "assemble asm-cpp programs with `--backend asm-emit` (the mid end never sees assembly)",
    )
}

static LLVM_IR_EMITS: &[EmitKind] = &[
    EmitKind::LlvmIr,
    EmitKind::Object,
    EmitKind::StaticLib,
    EmitKind::SharedLib,
    EmitKind::Executable,
];

impl CodegenBackend for LlvmIrBackend {
    fn descriptor(&self) -> BackendDescriptor {
        BackendDescriptor {
            backend_id: "llvm-ir",
            backend_family: "llvm",
            supported_emits: LLVM_IR_EMITS,
            requires_toolchain: true,
        }
    }

    fn compile_module_ir(
        &self,
        module: &VerifiedModuleIrV2,
        emit: EmitKind,
        opts: &CodegenOptions,
    ) -> DiagnosticResult<CodegenOutput> {
        // asm-cpp/0.1 (FEAT-F-04): preprocessed assembly is not representable
        // in LLVM IR; only `asm-emit` consumes it.
        if !module.module().asm_units.is_empty() {
            return Err(asm_units_refusal("llvm-ir"));
        }
        match emit {
            EmitKind::LlvmIr => {
                let text = codegen::emit_module(module, opts)?;
                Ok(CodegenOutput::new("llvm-ir", emit, text))
            }
            other => Err(native_codegen_error(
                "E-NATIVE-EMIT-UNSUPPORTED",
                format!(
                    "backend `llvm-ir` cannot emit final `{}` directly from a single module in Phase 1; use `--emit llvm-ir` or whole-program linking",
                    other.as_str()
                ),
                "use `utiny build --target native --emit llvm-ir` or link the whole verified program",
            )),
        }
    }

    fn compile_program_ir(
        &self,
        program: &VerifiedIrV2,
        emit: EmitKind,
        opts: &CodegenOptions,
    ) -> DiagnosticResult<CodegenOutput> {
        // asm-cpp/0.1 (FEAT-F-04): preprocessed assembly is not representable
        // in LLVM IR; only `asm-emit` consumes it.
        if !program.program().asm_units.is_empty() {
            return Err(asm_units_refusal("llvm-ir"));
        }
        match emit {
            EmitKind::LlvmIr => {
                let text = codegen::emit_program(program, opts)?;
                Ok(CodegenOutput::new("llvm-ir", emit, text))
            }
            EmitKind::Object => {
                let text = codegen::emit_program(program, opts)?;
                let mut out = CodegenOutput::new("llvm-ir", emit, text);
                out.warnings
                    .push("object bytes are produced by `ToolchainDriver`, not the SPI".to_owned());
                Ok(out)
            }
            other => Err(native_codegen_error(
                "E-NATIVE-EMIT-UNSUPPORTED",
                format!(
                    "backend `llvm-ir` emit form `{}` requires `ToolchainDriver` native linking (Phase 1 M2+)",
                    other.as_str()
                ),
                "currently supported via SPI: `llvm-ir` text; use `pipeline::build_native_executable` for executables",
            )),
        }
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        vec![
            ExplainRule {
                explain_id: "E-NATIVE-BACKEND-UNKNOWN".to_owned(),
                code: "E-NATIVE-BACKEND-UNKNOWN".to_owned(),
                category: "project_config".to_owned(),
                stage: "project_input".to_owned(),
                summary: "Unknown native code generation backend".to_owned(),
                rule: "the requested `--backend` identifier is not registered in the `BackendRegistry`".to_owned(),
                applicable_profiles: vec!["*".to_owned()],
                examples: vec![ExplainExample {
                    bad: "utiny build --target native --backend foo".to_owned(),
                    good: "utiny build --target native --backend llvm-ir".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-NATIVE-DUPLICATE-BACKEND".to_owned(),
                code: "E-NATIVE-DUPLICATE-BACKEND".to_owned(),
                category: "project_config".to_owned(),
                stage: "project_input".to_owned(),
                summary: "Duplicate code generation backend registration".to_owned(),
                rule: "each downstream backend must be registered with a globally unique backend identifier".to_owned(),
                applicable_profiles: vec!["*".to_owned()],
                examples: vec![ExplainExample {
                    bad: "BackendRegistry::register(llvm_ir_backend); BackendRegistry::register(llvm_ir_backend);".to_owned(),
                    good: "BackendRegistry::register(llvm_ir_backend); BackendRegistry::register(c11_emit_backend);".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-NATIVE-EMIT-UNSUPPORTED".to_owned(),
                code: "E-NATIVE-EMIT-UNSUPPORTED".to_owned(),
                category: "project_config".to_owned(),
                stage: "project_input".to_owned(),
                summary: "Requested emit form is unsupported by backend or target".to_owned(),
                rule: "the requested `--emit` form is not supported by the selected backend for the current compilation phase".to_owned(),
                applicable_profiles: vec!["*".to_owned()],
                examples: vec![ExplainExample {
                    bad: "utiny build --target utiny-vm64-v2 --emit exe".to_owned(),
                    good: "utiny build --target native --emit exe".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-NATIVE-OBJ-MULTI-MODULE".to_owned(),
                code: "E-NATIVE-OBJ-MULTI-MODULE".to_owned(),
                category: "project_config".to_owned(),
                stage: "project_input".to_owned(),
                summary: "Entry-less unlinked emission supports exactly one module".to_owned(),
                rule: "`--emit obj|llvm-ir|c11` without an entry symbol emits the single verified module without linking (N-01); a multi-module project has no single `--out` artifact to publish".to_owned(),
                applicable_profiles: vec!["*".to_owned()],
                examples: vec![ExplainExample {
                    bad: "utiny build --target native --emit obj  # a manifest with two entry-less modules".to_owned(),
                    good: "utiny build --target native --emit obj  # one translation unit per manifest".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "W-NATIVE-SAFETY-DISABLED".to_owned(),
                code: "W-NATIVE-SAFETY-DISABLED".to_owned(),
                category: "project_config".to_owned(),
                stage: "project_input".to_owned(),
                summary: "Deterministic runtime safety checks are disabled for this native build".to_owned(),
                rule: "`--safety-checks off` suppresses deterministic div-by-zero / overflow / bounds / null / shift / cast traps in the emitted native binary; the result is faster but no longer reproduces the VM's deterministic trap behavior on invalid programs".to_owned(),
                applicable_profiles: vec!["*".to_owned()],
                examples: vec![ExplainExample {
                    bad: "utiny build --target native --safety-checks off  # silent UB on div-by-zero".to_owned(),
                    good: "utiny build --target native --safety-checks on   # deterministic traps (default)".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-NATIVE-TARGET-MISMATCH".to_owned(),
                code: "E-NATIVE-TARGET-MISMATCH".to_owned(),
                category: "project_config".to_owned(),
                stage: "project_input".to_owned(),
                summary: "Incompatible profile or target requested for a native build".to_owned(),
                rule: "`--target native` requires a v2 IR language profile (c11/go1/c23/go1.27/py3/cpp20/rust2024); v1 VM-only profiles cannot be lowered to native code".to_owned(),
                applicable_profiles: vec!["*".to_owned()],
                examples: vec![ExplainExample {
                    bad: "utiny build --target native  # with a c0-safe/0.1 (v1) project".to_owned(),
                    good: "utiny build --target native  # with a c11/0.3 (v2) project".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-NATIVE-TOOLCHAIN-NOT-FOUND".to_owned(),
                code: "E-NATIVE-TOOLCHAIN-NOT-FOUND".to_owned(),
                category: "project_config".to_owned(),
                stage: "project_input".to_owned(),
                summary: "Native host toolchain not found".to_owned(),
                rule: "no usable native `clang`/`cc` could be located on the host PATH or via explicit `--cc` / `UTINY_CC` override".to_owned(),
                applicable_profiles: vec!["*".to_owned()],
                examples: vec![ExplainExample {
                    bad: "utiny build --target native --cc /missing/clang".to_owned(),
                    good: "utiny build --target native --cc /usr/bin/clang".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-NATIVE-TOOLCHAIN-FAILED".to_owned(),
                code: "E-NATIVE-TOOLCHAIN-FAILED".to_owned(),
                category: "project_config".to_owned(),
                stage: "codegen".to_owned(),
                summary: "Native toolchain invocation failed".to_owned(),
                rule: "the external native compiler or linker exited with a non-zero status while processing a verified `.ll` module".to_owned(),
                applicable_profiles: vec!["*".to_owned()],
                examples: vec![ExplainExample {
                    bad: "clang -x ir -c -o module.o module.ll  # exits 1 with an LLVM parse error".to_owned(),
                    good: "clang -x ir -c -o module.o module.ll  # exits 0 after fixing the emitted IR".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-NATIVE-UNSUPPORTED-TYPE".to_owned(),
                code: "E-NATIVE-UNSUPPORTED-TYPE".to_owned(),
                category: "project_config".to_owned(),
                stage: "codegen".to_owned(),
                summary: "Native backend does not yet support this IR type".to_owned(),
                rule: "the selected code generation backend cannot lower this verified IR type in the current phase".to_owned(),
                applicable_profiles: vec!["*".to_owned()],
                examples: vec![ExplainExample {
                    bad: "compiling a Go `map` directly via the Phase 1 M2 `llvm-ir` backend".to_owned(),
                    good: "wait for the Phase 1 M3 Go runtime lowering pipeline".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-NATIVE-UNSUPPORTED-INST".to_owned(),
                code: "E-NATIVE-UNSUPPORTED-INST".to_owned(),
                category: "project_config".to_owned(),
                stage: "codegen".to_owned(),
                summary: "Native backend does not yet support this IR instruction".to_owned(),
                rule: "the selected code generation backend cannot lower this verified IR instruction in the current phase".to_owned(),
                applicable_profiles: vec!["*".to_owned()],
                examples: vec![ExplainExample {
                    bad: "compiling a Go `select` channel operation directly via the Phase 1 M2 `llvm-ir` backend".to_owned(),
                    good: "wait for the Phase 1 M3 Go runtime lowering pipeline".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-NATIVE-ASM".to_owned(),
                code: "E-NATIVE-ASM".to_owned(),
                category: "project_config".to_owned(),
                stage: "codegen".to_owned(),
                summary: "Inline assembly is not representable in the llvm-ir backend".to_owned(),
                rule: "the `llvm-ir` backend cannot lower `AsmAt` inline-assembly instructions to LLVM IR; emit them through the `c11-emit` backend under the `c11-native` profile, where the asm block is printed verbatim for the downstream native compiler".to_owned(),
                applicable_profiles: vec!["*".to_owned()],
                examples: vec![ExplainExample {
                    bad: "utiny build --target native --backend llvm-ir  # on a c11-native/0.5 project that uses `asm`".to_owned(),
                    good: "utiny build --target native --backend c11-emit  # asm blocks pass through verbatim; the deterministic VM still refuses them as E-VM-ASM".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-NATIVE-STACK-UNDERFLOW".to_owned(),
                code: "E-NATIVE-STACK-UNDERFLOW".to_owned(),
                category: "project_config".to_owned(),
                stage: "codegen".to_owned(),
                summary: "Internal code generator operand stack underflow".to_owned(),
                rule: "the code generator encountered an unbalanced verified IR operand stack, indicating an internal compiler defect".to_owned(),
                applicable_profiles: vec!["*".to_owned()],
                examples: vec![ExplainExample {
                    bad: "an internal compiler bug produced a Return with an empty operand stack".to_owned(),
                    good: "report this internal error; verified IR must maintain a balanced operand stack".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-NATIVE-LINKER-FAILED".to_owned(),
                code: "E-NATIVE-LINKER-FAILED".to_owned(),
                category: "project_config".to_owned(),
                stage: "link".to_owned(),
                summary: "Native linker invocation failed".to_owned(),
                rule: "the external native linker/compiler driver exited with a non-zero status while linking native objects into the final artifact".to_owned(),
                applicable_profiles: vec!["*".to_owned()],
                examples: vec![ExplainExample {
                    bad: "clang module.o -o app  # exits 1: undefined symbol".to_owned(),
                    good: "clang module.o libutiny_rt_core.a -o app  # exits 0 after adding the missing runtime archive".to_owned(),
                    note: None,
                }],
            },
        ]
    }
}

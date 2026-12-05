//! `c11-emit` backend (`ADR-018` Phase 2 P2-4): SSA LIR → portable C11 source
//! → host `cc`/`ld`. The second downstream `CodegenBackend` (`SPEC-NATIVE-001`
//! AC-NATIVE-01): it consumes what `utiny-lir` produces where `llvm-ir`
//! consumes verified IR v2.

mod emit;

use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::{VerifiedIrV2, VerifiedModuleIrV2};
use utiny_lir::LirFunction;

use crate::spi::{
    BackendDescriptor, CodegenBackend, CodegenOptions, CodegenOutput, EmitKind, PipelineInput,
    native_codegen_error,
};

pub use emit::emit_lir_module_to_c11;

/// C11 source backend: LIR in, `.c` text out; the host toolchain links the rest.
pub struct C11EmitBackend;

static C11_EMITS: &[EmitKind] = &[
    EmitKind::C11,
    EmitKind::Object,
    EmitKind::StaticLib,
    EmitKind::SharedLib,
    EmitKind::Executable,
];

impl CodegenBackend for C11EmitBackend {
    fn descriptor(&self) -> BackendDescriptor {
        BackendDescriptor {
            backend_id: "c11-emit",
            backend_family: "c11",
            supported_emits: C11_EMITS,
            requires_toolchain: true,
        }
    }

    fn compile_module_ir(
        &self,
        _module: &VerifiedModuleIrV2,
        emit: EmitKind,
        _opts: &CodegenOptions,
    ) -> DiagnosticResult<CodegenOutput> {
        Err(refuses_ir_v2(emit))
    }

    fn compile_program_ir(
        &self,
        _program: &VerifiedIrV2,
        emit: EmitKind,
        _opts: &CodegenOptions,
    ) -> DiagnosticResult<CodegenOutput> {
        Err(refuses_ir_v2(emit))
    }

    fn pipeline_input(&self) -> PipelineInput {
        PipelineInput::Lir
    }

    fn compile_lir(
        &self,
        program: &[LirFunction],
        emit: EmitKind,
        opts: &CodegenOptions,
    ) -> DiagnosticResult<CodegenOutput> {
        if emit != EmitKind::C11 {
            return Err(native_codegen_error(
                "E-NATIVE-EMIT-UNSUPPORTED",
                format!(
                    "backend `c11-emit` emits `c11` text through the SPI; `{}` is produced by the pipeline and the host toolchain",
                    emit.as_str()
                ),
                "use `pipeline::build_native_artifact_with_backend` for obj/staticlib/cdylib/exe",
            ));
        }
        let text = emit_lir_module_to_c11(program, opts)?;
        Ok(CodegenOutput::new("c11-emit", emit, text))
    }
}

fn refuses_ir_v2(emit: EmitKind) -> Box<utiny_core::diagnostic::Diagnostic> {
    native_codegen_error(
        "E-NATIVE-EMIT-UNSUPPORTED",
        format!(
            "backend `c11-emit` reads SSA LIR (pipeline input `lir`), so it cannot emit `{}` from verified IR v2",
            emit.as_str()
        ),
        "lower the program with `utiny_lir::lower::lower_program_to_lir` and call `compile_lir`, or use `pipeline::build_native_artifact_with_backend`",
    )
}

//! Symmetric downstream `CodegenBackend` SPI (`SPEC-NATIVE-001` AC-NATIVE-01).

use std::collections::BTreeMap;
use std::fmt;

use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_core::diagnostic_explain::ExplainRule;
use utiny_ir::v2::{VerifiedIrV2, VerifiedModuleIrV2};
use utiny_lir::LirFunction;

/// Code generation options shared by all downstream backends (`SPEC-NATIVE-001` AC-NATIVE-06/07).
#[derive(Debug, Clone)]
pub struct CodegenOptions {
    /// Emit DWARF debug metadata (`!DICompileUnit` / `!DILocation`) using `sources` for line tables.
    pub debug: bool,
    /// Emit deterministic safety traps (div-by-zero / overflow / bounds / null). Default: true.
    pub safety_checks: bool,
    /// Optimization level hint for the downstream toolchain (0..=3). The `.ll` text itself is
    /// always emitted at O0-level; the level is forwarded to `clang` when compiling objects.
    pub opt_level: u8,
    /// UTF-8 source contents keyed by logical path (required for DWARF line tables when `debug`).
    pub sources: BTreeMap<String, String>,
    /// Explicit utiny.abi.v1 target triple; the module header and datalayout are
    /// stamped from it. `None` keeps the host default.
    pub target_triple: Option<String>,
    /// Entry-less unlinked emission (`emit_lir_module_to_c11_unlinked`) writes
    /// self-contained freestanding C: only clang's freestanding headers,
    /// explicit prototypes for every external callee and no hosted runtime
    /// shim. Derived from the manifest `stdlib` flag (`stdlib == false`).
    /// Default: false (hosted).
    pub freestanding: bool,
}

impl Default for CodegenOptions {
    fn default() -> Self {
        Self {
            debug: false,
            safety_checks: true,
            opt_level: 0,
            sources: BTreeMap::new(),
            target_triple: None,
            freestanding: false,
        }
    }
}

impl CodegenOptions {
    pub fn with_debug(sources: BTreeMap<String, String>) -> Self {
        Self {
            debug: true,
            safety_checks: true,
            opt_level: 0,
            sources,
            target_triple: None,
            freestanding: false,
        }
    }
}

/// Supported downstream artifact forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EmitKind {
    /// Pure offline textual LLVM IR (`.ll`) — never invokes an external toolchain.
    LlvmIr,
    /// Pure offline C11 source text (`.c`) — never invokes an external toolchain.
    C11,
    /// Pure offline preprocessed assembly text (`.S` audit form of the
    /// `asm-cpp/0.1` pipeline, FEAT-F-04) — never invokes an external toolchain.
    Asm,
    /// Native relocatable object file (`.o`).
    Object,
    /// Static library archive (`.a`).
    StaticLib,
    /// Dynamic shared library (`.dylib` / `.so`).
    SharedLib,
    /// Final native executable.
    Executable,
}

impl EmitKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LlvmIr => "llvm-ir",
            Self::C11 => "c11",
            Self::Asm => "asm",
            Self::Object => "obj",
            Self::StaticLib => "staticlib",
            Self::SharedLib => "cdylib",
            Self::Executable => "exe",
        }
    }
}

/// Which verified IR the build pipeline hands a backend (`ADR-018` Phase 2
/// P2-4): the two inputs are symmetric upstream of the backend, each with its
/// own compile entry point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipelineInput {
    /// The verified stack IR v2 (`VerifiedIrV2`).
    VerifiedIrV2,
    /// The SSA LIR that `utiny-lir` lowers from `VerifiedIrV2` and its
    /// `PassManager` optimizes at `-O1` and above.
    Lir,
}

/// Metadata descriptor for a downstream code generation backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendDescriptor {
    pub backend_id: &'static str,
    pub backend_family: &'static str,
    pub supported_emits: &'static [EmitKind],
    pub requires_toolchain: bool,
}

/// Textual or binary code generation result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodegenOutput {
    pub backend_id: &'static str,
    pub emit: EmitKind,
    pub text: String,
    pub warnings: Vec<String>,
}

impl CodegenOutput {
    pub fn new(backend_id: &'static str, emit: EmitKind, text: String) -> Self {
        Self {
            backend_id,
            emit,
            text,
            warnings: Vec::new(),
        }
    }
}

/// Symmetric downstream backend contract (mirrors upstream `LanguageFrontend`).
pub trait CodegenBackend: Send + Sync {
    fn descriptor(&self) -> BackendDescriptor;

    fn supports_emit(&self, emit: EmitKind) -> bool {
        self.descriptor().supported_emits.contains(&emit)
    }

    /// Compiles a single verified module into the requested emit form.
    /// M1 guarantees pure offline `.ll` text emission for `EmitKind::LlvmIr`.
    fn compile_module_ir(
        &self,
        module: &VerifiedModuleIrV2,
        emit: EmitKind,
        opts: &CodegenOptions,
    ) -> DiagnosticResult<CodegenOutput>;

    /// Compiles a whole verified program into the requested emit form.
    fn compile_program_ir(
        &self,
        program: &VerifiedIrV2,
        emit: EmitKind,
        opts: &CodegenOptions,
    ) -> DiagnosticResult<CodegenOutput>;

    /// The verified IR the build pipeline hands this backend.
    fn pipeline_input(&self) -> PipelineInput {
        PipelineInput::VerifiedIrV2
    }

    /// The textual emit form the native pipeline requests from this backend
    /// in its first (pure offline) step: `.ll` text for verified-IR backends,
    /// preprocessed assembly for `asm-emit`. The pipeline then feeds that
    /// text to the matching `ToolchainDriver` compile command (FEAT-F-04).
    fn text_emit(&self) -> EmitKind {
        EmitKind::LlvmIr
    }

    /// Compiles a whole SSA LIR program into the requested emit form. Only a
    /// backend whose [`pipeline_input`](Self::pipeline_input) is
    /// [`PipelineInput::Lir`] overrides this; every other backend reports
    /// `E-NATIVE-EMIT-UNSUPPORTED`.
    fn compile_lir(
        &self,
        _program: &[LirFunction],
        emit: EmitKind,
        _opts: &CodegenOptions,
    ) -> DiagnosticResult<CodegenOutput> {
        let backend_id = self.descriptor().backend_id;
        Err(native_codegen_error(
            "E-NATIVE-EMIT-UNSUPPORTED",
            format!(
                "backend `{backend_id}` reads verified IR v2, not SSA LIR, so it cannot emit `{}` from LIR",
                emit.as_str()
            ),
            "select a backend whose pipeline input is `lir` (for example `c11-emit`)",
        ))
    }

    /// Registers backend-specific diagnostic explanation rules for `utiny --explain CODE`.
    fn explain_rules(&self) -> Vec<ExplainRule> {
        Vec::new()
    }
}

impl fmt::Debug for dyn CodegenBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CodegenBackend")
            .field("backend_id", &self.descriptor().backend_id)
            .finish()
    }
}

pub fn native_config_error(code: &str, message: impl Into<String>, help: &str) -> Box<Diagnostic> {
    Diagnostic::project_config(code, message, help)
}

pub fn native_codegen_error(code: &str, message: impl Into<String>, help: &str) -> Box<Diagnostic> {
    let mut d = Diagnostic::project_config(code, message, help);
    d.stage = "codegen".to_owned();
    d
}

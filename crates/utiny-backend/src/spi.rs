//! Symmetric downstream `CodegenBackend` SPI (`SPEC-NATIVE-001` AC-NATIVE-01).

use std::collections::BTreeMap;
use std::fmt;

use utiny_base::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_base::diagnostic_explain::ExplainRule;
use utiny_ir::v2::{VerifiedIrV2, VerifiedModuleIrV2};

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
    /// Validated LLVM sanitizer passes (`address`, `undefined`, `thread`).
    pub sanitizers: Vec<String>,
}

impl Default for CodegenOptions {
    fn default() -> Self {
        Self {
            debug: false,
            safety_checks: true,
            opt_level: 0,
            sources: BTreeMap::new(),
            target_triple: None,
            sanitizers: Vec::new(),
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
            sanitizers: Vec::new(),
        }
    }
}

/// Validates and canonically sorts/deduplicates `--sanitize` names.
/// Only `address`, `undefined`, and `thread` are permitted.
pub fn validate_sanitizers(sanitizers: &[String]) -> DiagnosticResult<Vec<String>> {
    let mut out = Vec::with_capacity(sanitizers.len());
    for raw in sanitizers {
        let name = raw.trim();
        match name {
            "address" | "undefined" | "thread" => {
                if !out.iter().any(|existing: &String| existing == name) {
                    out.push(name.to_owned());
                }
            }
            _ => {
                return Err(native_config_error(
                    "E-NATIVE-SANITIZER-UNKNOWN",
                    format!("unknown sanitizer '{name}'"),
                    "supported sanitizers are: address, undefined, thread",
                ));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Supported downstream artifact forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EmitKind {
    /// Pure offline textual LLVM IR (`.ll`) — never invokes an external toolchain.
    LlvmIr,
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
            Self::Object => "obj",
            Self::StaticLib => "staticlib",
            Self::SharedLib => "cdylib",
            Self::Executable => "exe",
        }
    }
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

#[cfg(test)]
mod tests {
    use super::validate_sanitizers;

    #[test]
    fn validate_sanitizers_sorts_dedups_and_rejects_unknown() {
        let valid = vec![
            "undefined".to_owned(),
            " address ".to_owned(),
            "undefined".to_owned(),
            "thread".to_owned(),
        ];
        assert_eq!(
            validate_sanitizers(&valid).unwrap(),
            vec!["address", "thread", "undefined"]
        );
        assert!(validate_sanitizers(&[]).unwrap().is_empty());

        let err = validate_sanitizers(&["address".to_owned(), "bogus".to_owned()]).unwrap_err();
        assert_eq!(err.code, "E-NATIVE-SANITIZER-UNKNOWN");

        let empty = validate_sanitizers(&["".to_owned()]).unwrap_err();
        assert_eq!(empty.code, "E-NATIVE-SANITIZER-UNKNOWN");
    }
}

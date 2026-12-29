//! Target integer/pointer widths, C-ABI identifier validation, and shared
//! bridge digest/artifact/output plumbing.

use utiny_abi::{TargetSpec, is_valid_c_symbol, reserved_export_prefix};
use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_base::hash::Sha256Builder;
use utiny_frontend_spi::spi::{
    BridgeAbiSurface, BridgeArtifact, BridgeBuildKind, BridgeCompileContext, BridgeCompileOutput,
};

/// Target-driven `long` and pointer bit widths (LP64, LLP64, ILP32, wasm32).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetIntWidths {
    pub long_bits: u8,
    pub ptr_bits: u8,
}

impl TargetIntWidths {
    /// Strict lookup backed only by [`TargetSpec::from_triple`].
    pub fn from_spec_triple(triple: &str) -> Option<Self> {
        let spec = TargetSpec::from_triple(triple)?;
        let ptr_bits = spec.pointer_width * 8;
        let long_bits = if spec.pointer_width == 8 { 64 } else { 32 };
        Some(Self {
            long_bits,
            ptr_bits,
        })
    }

    /// Resolves widths for any supported or fallback target triple covering
    /// LP64 (`64/64`), LLP64 Windows (`32/64`), ILP32 (`32/32`), and `wasm32`.
    pub fn for_target(target_triple: &str) -> Self {
        let lower = target_triple.to_ascii_lowercase();
        let is_windows =
            lower.contains("-windows-") || lower.ends_with("-windows") || lower.contains("mingw");
        if let Some(spec) = TargetSpec::from_triple(target_triple) {
            let ptr_bits = spec.pointer_width * 8;
            let long_bits = if ptr_bits == 32 || is_windows { 32 } else { 64 };
            return Self {
                long_bits,
                ptr_bits,
            };
        }
        let arch = lower.split('-').next().unwrap_or("");
        let ptr_is_32 = matches!(
            arch,
            "wasm32"
                | "i686"
                | "i586"
                | "i486"
                | "i386"
                | "arm"
                | "armv6"
                | "armv7"
                | "armv7a"
                | "armv7l"
                | "armv7r"
                | "armv7s"
                | "thumb"
                | "riscv32"
                | "mips"
                | "mipsel"
                | "powerpc"
                | "sparc"
        ) || arch.starts_with("thumbv")
            || arch.starts_with("riscv32")
            || arch.starts_with("wasm32")
            || (arch.starts_with("armv") && !arch.starts_with("armv8_64"));
        let ptr_bits = if ptr_is_32 { 32 } else { 64 };
        let long_bits = if ptr_is_32 || is_windows { 32 } else { 64 };
        Self {
            long_bits,
            ptr_bits,
        }
    }

    pub fn ptr_bytes(self) -> u8 {
        self.ptr_bits / 8
    }

    pub fn ptr_is_32(self) -> bool {
        self.ptr_bits == 32
    }

    pub fn long_is_32(self) -> bool {
        self.long_bits == 32
    }
}

/// Returns `true` if `name` is a valid C ABI symbol (`[A-Za-z_][A-Za-z0-9_]{0,254}`).
pub fn is_valid_c_ident(name: &str) -> bool {
    is_valid_c_symbol(name)
}

/// Returns `true` if `name` uses a compiler/runtime reserved ABI prefix.
pub fn is_reserved_abi_prefix(name: &str) -> bool {
    reserved_export_prefix(name).is_some() || name.starts_with("__utiny_")
}

/// Constructs a standardized bridge compile-stage diagnostic.
pub fn bridge_error(
    code: &str,
    msg: impl Into<String>,
    help: impl Into<String>,
) -> Box<Diagnostic> {
    let mut diag = Diagnostic::project_config(code, msg, help);
    diag.category = "compiler_limitation".to_owned();
    diag.stage = "compile".to_owned();
    diag
}

/// Stable string tag for [`BridgeBuildKind`] used in cache/source digests.
pub fn build_kind_tag(kind: BridgeBuildKind) -> &'static str {
    match kind {
        BridgeBuildKind::CheckOnly => "check",
        BridgeBuildKind::LlvmIr => "llvm-ir",
        BridgeBuildKind::Object => "obj",
        BridgeBuildKind::StaticLib => "staticlib",
        BridgeBuildKind::SharedLib => "cdylib",
        BridgeBuildKind::Executable => "exe",
    }
}

/// Feeds a normalized ABI surface fingerprint into `hasher`.
pub fn append_abi_surface_digest(
    hasher: &mut Sha256Builder,
    domain: &str,
    abi: &BridgeAbiSurface,
    include_hidden: bool,
) {
    hasher.field(domain);
    hasher.field(&abi.module_id);
    hasher.field(if abi.has_entry_main { "main" } else { "nomain" });
    hasher.field(&abi.exports.len().to_string());
    for f in &abi.exports {
        hasher.field("exp");
        hasher.field(&f.symbol);
        if include_hidden {
            hasher.field(if f.is_hidden { "hidden" } else { "pub" });
        }
        hasher.field(if f.is_weak { "weak" } else { "strong" });
        hasher.field(&f.params.len().to_string());
        for p in &f.params {
            hasher.field(&p.key);
        }
        hasher.field(f.ret.as_ref().map_or("void", |r| r.key.as_str()));
    }
    hasher.field(&abi.imports.len().to_string());
    for f in &abi.imports {
        hasher.field("imp");
        hasher.field(&f.symbol);
        hasher.field(&f.params.len().to_string());
        for p in &f.params {
            hasher.field(&p.key);
        }
        hasher.field(f.ret.as_ref().map_or("void", |r| r.key.as_str()));
    }
}

/// Constructs an empty/failure [`BridgeCompileOutput`] with no SSA modules or
/// emitted artifacts.
pub fn empty_bridge_output(
    ctx: &BridgeCompileContext<'_>,
    source_digest: String,
    interface_digest: String,
    abi_surface: BridgeAbiSurface,
    diagnostics: DiagnosticBag,
) -> BridgeCompileOutput {
    BridgeCompileOutput {
        module_id: ctx.module.module_id.clone(),
        source_digest,
        interface_digest,
        ssa_modules: Vec::new(),
        artifacts: Vec::new(),
        abi_surface,
        extra_link_libs: Vec::new(),
        extra_link_args: Vec::new(),
        diagnostics,
    }
}

/// Wraps LLVM IR text into `Llvm18Ir` when `llvm_major == 18`, otherwise
/// `ForeignLlvmIr`.
pub fn make_llvm_ir_artifact(module_id: &str, llvm_major: u32, ir_text: String) -> BridgeArtifact {
    if llvm_major == 18 {
        BridgeArtifact::Llvm18Ir {
            module_id: module_id.to_owned(),
            ir_text,
        }
    } else {
        BridgeArtifact::ForeignLlvmIr {
            module_id: module_id.to_owned(),
            llvm_major,
            ir_text,
        }
    }
}

/// Builds a canonical single-profile `--explain` rule entry for a bridge diagnostic code.
#[allow(clippy::too_many_arguments)]
pub fn make_explain_rule(
    profile: &str,
    code: &str,
    category: &str,
    stage: &str,
    summary: &str,
    rule: &str,
    bad: &str,
    good: &str,
    note: &str,
) -> ExplainRule {
    ExplainRule {
        explain_id: code.to_owned(),
        code: code.to_owned(),
        category: category.to_owned(),
        stage: stage.to_owned(),
        summary: summary.to_owned(),
        rule: rule.to_owned(),
        applicable_profiles: vec![profile.to_owned()],
        examples: vec![ExplainExample {
            bad: bad.to_owned(),
            good: good.to_owned(),
            note: Some(note.to_owned()),
        }],
    }
}

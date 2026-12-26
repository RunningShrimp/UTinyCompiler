//! Auditable host native toolchain driver (SPEC-NATIVE-001 AC-NATIVE-02).
//!
//! Strict dual-mode contract:
//! - Pure offline deterministic mode (offline_emitter): emits .ll text with zero external processes.
//! - Native toolchain mode (discover): probes and invokes host clang/cc in a sanitized deterministic environment.
//!
//! Every process spawn is centralized in the process module. A fixed literal
//! launcher executes the probed compiler; dynamic paths are argv entries only.

use std::path::{Path, PathBuf};

use utiny_base::diagnostic::DiagnosticResult;
use utiny_ir::v2::VerifiedModuleIrV2;

use crate::codegen;
use crate::spi::CodegenOptions;

mod artifact;
mod compile;
mod link;
mod probe;
mod process;
mod runtime_compile;
mod support;

use probe::{is_clang_driver, query_target_triple, query_version, resolve_cc, resolve_linker};
use support::hex_digest;

#[derive(Debug, Clone, Default)]
pub struct ToolchainOptions {
    pub cc_override: Option<PathBuf>,
    pub linker_override: Option<PathBuf>,
    pub sysroot: Option<PathBuf>,
    pub target_triple_override: Option<String>,
}

/// Highest -O level the host compiler is asked for.
const MAX_HOST_OPT_LEVEL: u8 = 3;
/// Longest toolchain stderr tail kept in a diagnostic message.
const TOOLCHAIN_STDERR_CLIP_CHARS: usize = 512;

#[derive(Debug, Clone)]
pub struct ToolchainDriver {
    cc_path: PathBuf,
    cc_is_clang: bool,
    /// Program used to link: the explicit `--linker` override when probed, else
    /// the probed compiler driver (default linking mode).
    linker_path: PathBuf,
    linker_is_clang: bool,
    cc_version: String,
    target_triple: String,
    /// True when the caller chose the triple via --target-triple, so every
    /// clang invocation must carry -target to agree with the module header.
    explicit_target: bool,
    sysroot: Option<PathBuf>,
    fingerprint: String,
    offline_only: bool,
}

impl ToolchainDriver {
    /// Creates a pure offline emitter that never invokes any external process.
    pub fn offline_emitter() -> Self {
        let fingerprint = hex_digest(b"utiny.offline.emitter.v1");
        Self {
            cc_path: PathBuf::from("/offline/none"),
            cc_is_clang: false,
            linker_path: PathBuf::from("/offline/none"),
            linker_is_clang: false,
            cc_version: "offline".to_owned(),
            target_triple: "offline-offline-offline".to_owned(),
            explicit_target: false,
            sysroot: None,
            fingerprint,
            offline_only: true,
        }
    }

    /// Probes the host native toolchain (clang -> cc -> explicit override).
    pub fn discover(opts: ToolchainOptions) -> DiagnosticResult<Self> {
        let cc_path = resolve_cc(&opts)?;
        // An explicit `--linker` is probed like `--cc`; absent one, linking goes
        // through the probed compiler driver (its default linker behavior).
        let linker_path = resolve_linker(&opts)?.unwrap_or_else(|| cc_path.clone());
        let cc_version = query_version(&cc_path)?;
        let cc_is_clang = cc_version.to_ascii_lowercase().contains("clang");
        let linker_is_clang = if linker_path == cc_path {
            cc_is_clang
        } else {
            is_clang_driver(&linker_path)
        };
        let explicit_target = opts.target_triple_override.is_some();
        let target_triple = opts.target_triple_override.clone().unwrap_or_else(|| {
            query_target_triple(&cc_path).unwrap_or_else(|_| "unknown-unknown-unknown".to_owned())
        });

        let mut material = Vec::new();
        material.extend_from_slice(cc_path.to_string_lossy().as_bytes());
        material.push(0);
        material.extend_from_slice(cc_version.as_bytes());
        material.push(0);
        material.extend_from_slice(target_triple.as_bytes());
        if let Some(sysroot) = &opts.sysroot {
            material.push(0);
            material.extend_from_slice(sysroot.to_string_lossy().as_bytes());
        }
        let fingerprint = hex_digest(&material);

        Ok(Self {
            cc_path,
            cc_is_clang,
            linker_path,
            linker_is_clang,
            cc_version,
            target_triple,
            explicit_target,
            sysroot: opts.sysroot,
            fingerprint,
            offline_only: false,
        })
    }

    pub fn cc_path(&self) -> &Path {
        &self.cc_path
    }

    /// The resolved linking program: the explicit `--linker` override when one
    /// was probed, else the probed compiler driver.
    pub fn linker_path(&self) -> &Path {
        &self.linker_path
    }

    pub fn cc_version(&self) -> &str {
        &self.cc_version
    }

    pub fn target_triple(&self) -> &str {
        &self.target_triple
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub fn is_offline_only(&self) -> bool {
        self.offline_only
    }

    /// True when the build pinned the target triple explicitly.
    pub fn has_explicit_target(&self) -> bool {
        self.explicit_target
    }

    /// Appends `--sysroot=<path>` when configured on `ToolchainOptions`.
    pub(super) fn apply_sysroot(&self, command: &mut process::ToolchainCommand) {
        if let Some(sysroot) = &self.sysroot {
            command.arg(format!("--sysroot={}", sysroot.display()));
        }
    }

    /// Appends `-target <triple>` when invoking a clang driver (GNU gcc/cc does
    /// not accept `-target`).
    pub(super) fn apply_explicit_target(&self, command: &mut process::ToolchainCommand) {
        if self.cc_is_clang
            && (self.explicit_target || self.target_triple != "offline-offline-offline")
        {
            command.arg("-target").arg(&self.target_triple);
        }
    }

    /// Appends `-target <triple>` when invoking the resolved linker driver and
    /// it is clang (GNU gcc/cc rejects `-target`).
    pub(super) fn apply_linker_target(&self, command: &mut process::ToolchainCommand) {
        if self.linker_is_clang
            && (self.explicit_target || self.target_triple != "offline-offline-offline")
        {
            command.arg("-target").arg(&self.target_triple);
        }
    }

    /// Codegen options for this driver: an explicit triple overrides the host
    /// header triple and datalayout so -target and the module agree.
    pub(super) fn codegen_options_with_target(&self, base: &CodegenOptions) -> CodegenOptions {
        let mut opts = base.clone();
        if self.explicit_target {
            opts.target_triple = Some(self.target_triple.clone());
        }
        opts
    }

    /// Pure offline .ll text emission (never invokes external processes).
    pub fn emit_llvm_ir_text(&self, module: &VerifiedModuleIrV2) -> DiagnosticResult<String> {
        codegen::emit_module(module, &CodegenOptions::default())
    }
}

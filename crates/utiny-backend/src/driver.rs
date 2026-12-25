//! Auditable host native toolchain driver (SPEC-NATIVE-001 AC-NATIVE-02).
//!
//! Strict dual-mode contract:
//! - Pure offline deterministic mode (offline_emitter): emits .ll text with zero external processes.
//! - Native toolchain mode (discover): probes and invokes host clang/cc in a sanitized deterministic environment.
//!
//! Every process spawn is centralized in the process module. A fixed literal
//! launcher executes the probed compiler; dynamic paths are argv entries only.

use std::path::{Path, PathBuf};

use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::VerifiedModuleIrV2;

use crate::codegen;
use crate::spi::CodegenOptions;

mod artifact;
mod asm_compile;
mod compile;
mod link;
mod probe;
mod process;
mod runtime_compile;
mod support;

use probe::{query_target_triple, query_version, resolve_cc, resolve_linker};
use support::hex_digest;

#[derive(Debug, Clone, Default)]
pub struct ToolchainOptions {
    pub cc_override: Option<PathBuf>,
    pub linker_override: Option<PathBuf>,
    pub sysroot: Option<PathBuf>,
    pub target_triple_override: Option<String>,
    /// Caller-supplied downstream compiler flags (`--cc-arg`, FEAT-F-02):
    /// appended to every compile command, never to a link command, and folded
    /// into the toolchain fingerprint.
    pub cc_args: Vec<String>,
    /// Append `-ffreestanding` to the fixed C compile flag set (entry-less
    /// freestanding lane only). Default: false.
    pub freestanding: bool,
}

/// Highest -O level the host compiler is asked for.
const MAX_HOST_OPT_LEVEL: u8 = 3;
/// Longest toolchain stderr tail kept in a diagnostic message.
const TOOLCHAIN_STDERR_CLIP_CHARS: usize = 512;

#[derive(Debug, Clone)]
pub struct ToolchainDriver {
    cc_path: PathBuf,
    /// Program used to link: the explicit `--linker` override when probed, else
    /// the probed compiler driver (default linking mode).
    linker_path: PathBuf,
    cc_version: String,
    target_triple: String,
    /// True when the caller chose the triple via --target-triple, so every
    /// clang invocation must carry -target to agree with the module header.
    explicit_target: bool,
    fingerprint: String,
    /// Caller-supplied `--cc-arg` flags (FEAT-F-02), appended verbatim to
    /// every compile command after the fixed arguments and `-target`; never
    /// applied to link commands.
    extra_cc_args: Vec<String>,
    offline_only: bool,
    /// Entry-less freestanding lane: the fixed C flag set carries
    /// `-ffreestanding` (unless the caller already supplied it).
    freestanding: bool,
}

impl ToolchainDriver {
    /// Creates a pure offline emitter that never invokes any external process.
    pub fn offline_emitter() -> Self {
        let fingerprint = hex_digest(b"utiny.offline.emitter.v1");
        Self {
            cc_path: PathBuf::from("/offline/none"),
            linker_path: PathBuf::from("/offline/none"),
            cc_version: "offline".to_owned(),
            target_triple: "offline-offline-offline".to_owned(),
            explicit_target: false,
            fingerprint,
            extra_cc_args: Vec::new(),
            offline_only: true,
            freestanding: false,
        }
    }

    /// Probes the host native toolchain (clang -> cc -> explicit override).
    pub fn discover(opts: ToolchainOptions) -> DiagnosticResult<Self> {
        let cc_path = resolve_cc(&opts)?;
        // An explicit `--linker` is probed like `--cc`; absent one, linking goes
        // through the probed compiler driver (its default linker behavior).
        let linker_path = resolve_linker(&opts)?.unwrap_or_else(|| cc_path.clone());
        let cc_version = query_version(&cc_path)?;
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
        // The `--cc-arg` set is part of the toolchain identity (FEAT-F-02): it
        // changes every object the compiler emits, so every cache keyed by the
        // fingerprint (runtime archives, per-module `.o`) partitions on it,
        // argument order included. An empty set keeps the pre-F-02 material so
        // existing host-build fingerprints stay byte-identical.
        if !opts.cc_args.is_empty() {
            material.push(0);
            for arg in &opts.cc_args {
                material.extend_from_slice(arg.as_bytes());
                material.push(0);
            }
        }
        if opts.freestanding {
            material.extend_from_slice(b"\0-ffreestanding");
        }
        let fingerprint = hex_digest(&material);

        Ok(Self {
            cc_path,
            linker_path,
            cc_version,
            target_triple,
            explicit_target,
            fingerprint,
            extra_cc_args: opts.cc_args,
            offline_only: false,
            freestanding: opts.freestanding,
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

    /// The caller-supplied downstream compiler flags (`--cc-arg`).
    pub fn extra_cc_args(&self) -> &[String] {
        &self.extra_cc_args
    }

    /// Appends the caller's `--cc-arg` flags, verbatim and in command line
    /// order, at the very end of a compile command (after the fixed arguments
    /// and `-target`). Compile-only: the link commands in `driver/link.rs`
    /// never call this, so link argument passthrough stays out of scope
    /// (FEAT-F-02).
    pub(super) fn append_extra_cc_args(&self, command: &mut process::ToolchainCommand) {
        for arg in &self.extra_cc_args {
            command.arg(arg);
        }
    }

    /// Appends -target <triple> when the caller chose the triple explicitly.
    /// Host builds stay byte-identical: no flag is added for the probed host.
    pub(super) fn apply_explicit_target(&self, command: &mut process::ToolchainCommand) {
        // Always pin -target: Debian's clang defaults to its build-time
        // triple (e.g. x86_64-linux-gnu even when running on arm64), which
        // resolves the wrong multiarch headers. The discovered host triple is
        // authoritative for host builds, the override for cross builds.
        if self.explicit_target || self.target_triple != "offline-offline-offline" {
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

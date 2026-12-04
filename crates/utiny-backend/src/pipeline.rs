//! End-to-end native executable build pipeline (`SPEC-NATIVE-001` AC-NATIVE-03/05/08).
//!
//! Orchestrates: verified IR → `.ll` → `.o` (via `ToolchainDriver`) → on-demand
//! runtime archives → final linked native executable. Deterministic, atomic
//! publish, and **zero toolchain invocation for pure `--emit llvm-ir` paths**.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::VerifiedIrV2;

use crate::codegen;
use crate::driver::{ToolchainDriver, ToolchainOptions};
use crate::runtime::required_components;
use crate::spi::{CodegenOptions, EmitKind};

#[derive(Debug, Clone)]
pub struct NativeBuildOptions {
    /// Persistent cache directory (`<cache>/v4/{obj,rt}/`).
    pub cache_dir: PathBuf,
    /// Emit DWARF debug metadata into `.ll` and pass `-g` to the linker.
    pub debug: bool,
    /// Downstream toolchain optimization level (0..=3) for object compilation.
    pub opt_level: u8,
    /// Emit deterministic safety traps (div0/overflow/bounds/null/shift/cast/slice).
    pub safety_checks: bool,
    /// UTF-8 sources keyed by logical path (required for DWARF line tables).
    pub sources: BTreeMap<String, String>,
    /// Optional explicit native compiler override (`--cc` / `UTINY_CC`).
    pub cc_override: Option<PathBuf>,
}

impl Default for NativeBuildOptions {
    fn default() -> Self {
        Self {
            cache_dir: PathBuf::from(".utiny/cache"),
            debug: false,
            opt_level: 0,
            safety_checks: true,
            sources: BTreeMap::new(),
            cc_override: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct NativeBuildInfo {
    pub exe_path: PathBuf,
    pub llvm_ir: String,
    pub runtime_archives: Vec<PathBuf>,
    pub zero_runtime: bool,
    pub toolchain_fingerprint: String,
    /// The emitted artifact path (equals `exe_path` for `EmitKind::Executable`).
    pub artifact_path: PathBuf,
    /// The emit form that produced `artifact_path`.
    pub emit: EmitKind,
}

/// Builds a verified whole program into a standalone native executable.
///
/// Guarantees (AC-NATIVE-03): this function is only ever called with a
/// `VerifiedIrV2`; any frontend/type error aborts the pipeline *before* any
/// toolchain subprocess is spawned and never publishes a partial artifact.
pub fn build_native_executable(
    program: &VerifiedIrV2,
    out_path: &Path,
    opts: &NativeBuildOptions,
) -> DiagnosticResult<NativeBuildInfo> {
    build_native_artifact(program, out_path, EmitKind::Executable, opts)
}

/// Builds a verified whole program into the requested native artifact form
/// (`SPEC-NATIVE-001` AC-NATIVE-02/05/08, Phase 1 M3-e).
///
/// Forms: `exe` (linked executable), `obj` (single relocatable `.o`),
/// `staticlib` (`ar`-archived `.a`), `cdylib` (`-shared` `.dylib`/`.so`),
/// `llvm-ir` (pure offline text `.ll`, zero toolchain). Runtime archives are
/// compiled on demand and linked into `exe`/`cdylib` (and bundled into
/// `staticlib` via a second `ar` pass over the runtime objects).
pub fn build_native_artifact(
    program: &VerifiedIrV2,
    out_path: &Path,
    emit: EmitKind,
    opts: &NativeBuildOptions,
) -> DiagnosticResult<NativeBuildInfo> {
    let cg_opts = CodegenOptions {
        debug: opts.debug,
        safety_checks: opts.safety_checks,
        opt_level: opts.opt_level,
        sources: opts.sources.clone(),
    };
    // 1. Pure offline `.ll` emission (zero subprocess)
    let ll_text = codegen::emit_program(program, &cg_opts)?;

    // 2. Runtime component scan
    let comps = required_components(program.program(), opts.safety_checks);
    let zero_runtime = comps.is_empty();

    // 3a. Pure offline `llvm-ir`: write text, never invoke the toolchain.
    if emit == EmitKind::LlvmIr {
        std::fs::write(out_path, &ll_text).map_err(|e| {
            crate::spi::native_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!("failed to write llvm-ir `{}`: {e}", out_path.display()),
                "check output directory permissions",
            )
        })?;
        return Ok(NativeBuildInfo {
            exe_path: out_path.to_path_buf(),
            llvm_ir: ll_text,
            runtime_archives: Vec::new(),
            zero_runtime,
            toolchain_fingerprint: String::new(),
            artifact_path: out_path.to_path_buf(),
            emit,
        });
    }

    // 3b. Toolchain forms: discover driver, compile .ll -> .o, stage runtime.
    let driver = ToolchainDriver::discover(ToolchainOptions {
        cc_override: opts.cc_override.clone(),
        ..ToolchainOptions::default()
    })?;
    let obj = driver.compile_ll_text_to_object(&ll_text, opts.opt_level)?;

    let mut runtime_archives: Vec<PathBuf> = Vec::new();
    for comp in &comps {
        let path = driver.ensure_runtime_object(
            *comp,
            &opts.cache_dir,
            opts.opt_level,
            opts.safety_checks,
        )?;
        runtime_archives.push(path);
    }

    match emit {
        EmitKind::Object => {
            // Publish the single whole-program object file.
            std::fs::write(out_path, &obj).map_err(|e| {
                crate::spi::native_codegen_error(
                    "E-NATIVE-TOOLCHAIN-FAILED",
                    format!("failed to write object `{}`: {e}", out_path.display()),
                    "check output directory permissions",
                )
            })?;
        }
        EmitKind::StaticLib => {
            driver.archive_staticlib(std::slice::from_ref(&obj), out_path, &opts.cache_dir)?;
        }
        EmitKind::SharedLib => {
            driver.link_shared(
                std::slice::from_ref(&obj),
                &runtime_archives,
                out_path,
                &opts.cache_dir,
                opts.debug,
            )?;
        }
        EmitKind::Executable => {
            driver.link_executable(
                std::slice::from_ref(&obj),
                &runtime_archives,
                out_path,
                &opts.cache_dir,
                opts.debug,
            )?;
        }
        EmitKind::LlvmIr => unreachable!("llvm-ir handled above"),
    }

    Ok(NativeBuildInfo {
        exe_path: out_path.to_path_buf(),
        llvm_ir: ll_text,
        runtime_archives,
        zero_runtime,
        toolchain_fingerprint: driver.fingerprint().to_owned(),
        artifact_path: out_path.to_path_buf(),
        emit,
    })
}

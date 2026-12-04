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
use crate::spi::CodegenOptions;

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

    // 3. Toolchain: compile .ll -> .o, lazily compile runtime archives, link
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

    driver.link_executable(
        std::slice::from_ref(&obj),
        &runtime_archives,
        out_path,
        &opts.cache_dir,
        opts.debug,
    )?;

    Ok(NativeBuildInfo {
        exe_path: out_path.to_path_buf(),
        llvm_ir: ll_text,
        runtime_archives,
        zero_runtime,
        toolchain_fingerprint: driver.fingerprint().to_owned(),
    })
}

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
    /// Extra `-L DIR` library search paths forwarded to the linker (AC-NATIVE-07).
    pub link_dirs: Vec<PathBuf>,
    /// Extra `-l LIB` library names forwarded to the linker (AC-NATIVE-07).
    pub link_libs: Vec<String>,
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
            link_dirs: Vec::new(),
            link_libs: Vec::new(),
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
    let obj = driver.compile_ll_text_to_object(&ll_text, opts.opt_level, opts.debug)?;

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
                &opts.link_dirs,
                &opts.link_libs,
            )?;
        }
        EmitKind::Executable => {
            driver.link_executable(
                std::slice::from_ref(&obj),
                &runtime_archives,
                out_path,
                &opts.cache_dir,
                opts.debug,
                &opts.link_dirs,
                &opts.link_libs,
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

// ============================================================================
// Per-module native pipeline (Phase 1 M3-e part B, AC-NATIVE-08)
// ============================================================================

/// Builds a verified multi-module project into a native executable by compiling
/// each module to its own cached `.o` and linking them (per-module Early Cutoff).
///
/// Determinism & Early Cutoff (AC-NATIVE-08):
/// - Modules are compiled in canonical `module_id` sorted order;
/// - Each module's `.o` is cached at `<cache>/v4/obj/mod_<key>.o`, where `key`
///   binds `(module_ir_digest, backend_id, target_triple, opt_level, debug,
///   safety_checks, toolchain_fingerprint)`. A module-private edit changes only
///   that module's digest → only that `.o` is recompiled; unchanged modules hit
///   the cache and are reused byte-for-byte;
/// - Global symbols (`utiny_dyn_call_dispatch` / `__eq_<N>` / itables) are emitted
///   with `private` linkage inside each module, so per-module objects link without
///   duplicate-symbol conflicts (each module is self-contained).
pub fn build_native_modular(
    modules: &[utiny_ir::v2::VerifiedModuleIrV2],
    entry_symbol: &str,
    out_path: &Path,
    opts: &NativeBuildOptions,
) -> DiagnosticResult<NativeBuildInfo> {
    use sha2::{Digest, Sha256};
    use utiny_ir::v2::link_modules_v2;

    // 1. Link the whole program (mandatory verify) for runtime scanning + glue.
    let mut sorted: Vec<&utiny_ir::v2::VerifiedModuleIrV2> = modules.iter().collect();
    sorted.sort_by(|a, b| a.module().module_id.cmp(&b.module().module_id));
    let first = sorted.first().ok_or_else(|| {
        crate::spi::native_config_error("E-LINK-ENTRY", "no modules provided", "")
    })?;
    let profile = first.module().language_profile.clone();
    let target = first.module().target.clone();
    let snapshot = first.module().snapshot_id.clone();
    let program = link_modules_v2(&profile, &target, &snapshot, entry_symbol, modules, &[])?;

    // 2. Runtime component scan on the linked whole program.
    let comps = required_components(program.program(), opts.safety_checks);
    let zero_runtime = comps.is_empty();

    // 3. Toolchain driver + runtime archives.
    let driver = ToolchainDriver::discover(ToolchainOptions {
        cc_override: opts.cc_override.clone(),
        ..ToolchainOptions::default()
    })?;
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

    // 4. Per-module .o with Early Cutoff caching.
    let cg_opts = CodegenOptions {
        debug: opts.debug,
        safety_checks: opts.safety_checks,
        opt_level: opts.opt_level,
        sources: opts.sources.clone(),
    };
    let obj_dir = opts.cache_dir.join("v4").join("obj");
    std::fs::create_dir_all(&obj_dir).map_err(|e| {
        crate::spi::native_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!(
                "failed to create object cache dir `{}`: {e}",
                obj_dir.display()
            ),
            "check cache directory permissions",
        )
    })?;
    let mut obj_bytes: Vec<Vec<u8>> = Vec::with_capacity(sorted.len());
    let mut ll_concat = String::new();
    for m in &sorted {
        let module = m.module();
        // module_ir_digest covers the FULL module (private bodies included), so a
        // private edit changes the key while an unchanged module keeps it.
        let module_bytes = serde_json::to_vec(module).expect("ModuleIrV2 serializable for digest");
        let module_digest = format!("{:x}", Sha256::digest(&module_bytes));
        let key_material = format!(
            "{module_digest}|llvm-ir|{}|{}|{}|{}|{}",
            driver.target_triple(),
            opts.opt_level,
            opts.debug,
            opts.safety_checks,
            driver.fingerprint()
        );
        let key = format!("{:x}", Sha256::digest(key_material.as_bytes()));
        let obj_path = obj_dir.join(format!("mod_{key}.o"));
        let bytes = if obj_path.is_file() {
            std::fs::read(&obj_path).map_err(|e| {
                crate::spi::native_codegen_error(
                    "E-NATIVE-TOOLCHAIN-FAILED",
                    format!("failed to read cached object `{}`: {e}", obj_path.display()),
                    "check cache directory permissions",
                )
            })?
        } else {
            let ll = codegen::emit_module(m, &cg_opts)?;
            ll_concat.push_str(&ll);
            let obj = driver.compile_ll_text_to_object(&ll, opts.opt_level, opts.debug)?;
            let tmp = obj_dir.join(format!(".mod_{key}.o.tmp"));
            std::fs::write(&tmp, &obj).map_err(|e| {
                crate::spi::native_codegen_error(
                    "E-NATIVE-TOOLCHAIN-FAILED",
                    format!("failed to write object `{}`: {e}", tmp.display()),
                    "check cache directory permissions",
                )
            })?;
            std::fs::rename(&tmp, &obj_path).map_err(|e| {
                crate::spi::native_codegen_error(
                    "E-NATIVE-TOOLCHAIN-FAILED",
                    format!("failed to publish object `{}`: {e}", obj_path.display()),
                    "check cache directory permissions",
                )
            })?;
            obj
        };
        obj_bytes.push(bytes);
    }

    // 5. Link all module .o + runtime into the final executable.
    driver.link_executable(
        &obj_bytes,
        &runtime_archives,
        out_path,
        &opts.cache_dir,
        opts.debug,
        &opts.link_dirs,
        &opts.link_libs,
    )?;

    Ok(NativeBuildInfo {
        exe_path: out_path.to_path_buf(),
        llvm_ir: ll_concat,
        runtime_archives,
        zero_runtime,
        toolchain_fingerprint: driver.fingerprint().to_owned(),
        artifact_path: out_path.to_path_buf(),
        emit: EmitKind::Executable,
    })
}

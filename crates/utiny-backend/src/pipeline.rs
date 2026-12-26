//! End-to-end native artifact build pipeline (`SPEC-NATIVE-001` AC-NATIVE-03/05/08).
//!
//! The downstream `llvm-ir` backend reads verified IR v2:
//! verified IR → `.ll` → `.o` (via `ToolchainDriver`) → on-demand runtime
//! archives → final linked native artifact. Builds are deterministic, publish
//! atomically, and **never invoke the toolchain for pure text emission**
//! (`--emit llvm-ir`).

use crate::codegen;
use crate::driver::{ToolchainDriver, ToolchainOptions};
use crate::registry::BackendRegistry;
use crate::runtime::required_components;
use crate::spi::{CodegenBackend, CodegenOptions, EmitKind, native_codegen_error};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use utiny_base::diagnostic::DiagnosticResult;
use utiny_ir::v2::VerifiedIrV2;

// --- native_build_options ---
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
    /// Optional explicit native linker override (`--linker`); when absent the
    /// probed compiler driver links by default.
    pub linker_override: Option<PathBuf>,
    /// Optional explicit toolchain `--sysroot=<path>` forwarded to clang/cc.
    pub sysroot: Option<PathBuf>,
    /// Extra `-L DIR` library search paths forwarded to the linker (AC-NATIVE-07).
    pub link_dirs: Vec<PathBuf>,
    /// Extra `-l LIB` library names forwarded to the linker (AC-NATIVE-07).
    pub link_libs: Vec<String>,
    /// Explicit utiny.abi.v1 target triple for this build (ABI-IDENT-06).
    pub target_triple: Option<String>,
    /// LLVM sanitizers forwarded as `-fsanitize=<csv> -fno-omit-frame-pointer`.
    pub sanitizers: Vec<String>,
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
            linker_override: None,
            sysroot: None,
            link_dirs: Vec::new(),
            link_libs: Vec::new(),
            target_triple: None,
            sanitizers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct NativeBuildInfo {
    pub exe_path: PathBuf,
    /// The `.ll` text of a verified-IR-v2 backend; empty for a LIR backend.
    pub llvm_ir: String,
    pub runtime_archives: Vec<PathBuf>,
    pub zero_runtime: bool,
    pub toolchain_fingerprint: String,
    /// The emitted artifact path (equals `exe_path` for `EmitKind::Executable`).
    pub artifact_path: PathBuf,
    /// The emit form that produced `artifact_path`.
    pub emit: EmitKind,
}

/// The backend a build uses when the caller names none.
pub const DEFAULT_BACKEND: &str = "llvm-ir";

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
/// (`SPEC-NATIVE-001` AC-NATIVE-02/05/08, Phase 1 M3-e) with the default backend.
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
    let backend = BackendRegistry::builtin().get(DEFAULT_BACKEND)?;
    build_native_artifact_with_backend(program, out_path, emit, opts, backend.as_ref())
}

/// Builds a verified whole program into the requested form with `backend`.
///
/// A form the backend does not list is refused before anything is written.
pub fn build_native_artifact_with_backend(
    program: &VerifiedIrV2,
    out_path: &Path,
    emit: EmitKind,
    opts: &NativeBuildOptions,
    backend: &dyn CodegenBackend,
) -> DiagnosticResult<NativeBuildInfo> {
    if let Some(triple) = opts.target_triple.as_deref() {
        if utiny_abi::abi_target(triple).is_none() {
            let supported = utiny_abi::SUPPORTED_TARGET_TRIPLES.join(" or ");
            return Err(crate::spi::native_config_error(
                "E-ABI-TARGET-UNSUPPORTED",
                format!("target triple '{triple}' is not in the utiny.abi.v1 identity table"),
                &format!("supported native targets are {supported} (ABI-IDENT-06)"),
            ));
        }
    }
    let sanitizers = crate::spi::validate_sanitizers(&opts.sanitizers)?;
    let mut normalized_opts = opts.clone();
    normalized_opts.sanitizers = sanitizers;
    if !backend.supports_emit(emit) {
        return Err(native_codegen_error(
            "E-NATIVE-EMIT-UNSUPPORTED",
            format!(
                "backend `{}` does not support emit form `{}`",
                backend.descriptor().backend_id,
                emit.as_str()
            ),
            "pick an emit form the backend lists in `BackendDescriptor::supported_emits`",
        ));
    }
    build_from_verified_ir(program, out_path, emit, &normalized_opts, backend)
}

/// The verified-IR-v2 route: `.ll` text, then objects, runtime archives and the link.
fn build_from_verified_ir(
    program: &VerifiedIrV2,
    out_path: &Path,
    emit: EmitKind,
    opts: &NativeBuildOptions,
    backend: &dyn CodegenBackend,
) -> DiagnosticResult<NativeBuildInfo> {
    let cg_opts = codegen_options(opts);
    // 1. Pure offline `.ll` emission (zero subprocess)
    let ll_text = backend
        .compile_program_ir(program, EmitKind::LlvmIr, &cg_opts)?
        .text;

    // 2. Runtime component scan
    let comps = required_components(program.program(), opts.safety_checks);
    let zero_runtime = comps.is_empty();

    // 3a. Pure offline `llvm-ir`: write text, never invoke the toolchain.
    if emit == EmitKind::LlvmIr {
        write_artifact(out_path, ll_text.as_bytes(), "llvm-ir")?;
        return Ok(offline_info(out_path, emit, ll_text, zero_runtime));
    }

    // 3b. Toolchain forms: discover driver, compile .ll -> .o, stage runtime.
    let driver = discover_driver(opts)?;
    let obj = driver.compile_ll_text_to_object_with_pic(
        &ll_text,
        opts.opt_level,
        opts.debug,
        emit == EmitKind::SharedLib,
        &opts.sanitizers,
    )?;

    let mut runtime_archives: Vec<PathBuf> = Vec::new();
    for comp in &comps {
        let path = driver.ensure_runtime_object(
            *comp,
            &opts.cache_dir,
            opts.opt_level,
            opts.safety_checks,
            &opts.sanitizers,
        )?;
        runtime_archives.push(path);
    }
    finish_toolchain_form(&driver, emit, &obj, &runtime_archives, out_path, opts)?;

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

fn codegen_options(opts: &NativeBuildOptions) -> CodegenOptions {
    CodegenOptions {
        debug: opts.debug,
        safety_checks: opts.safety_checks,
        opt_level: opts.opt_level,
        sources: opts.sources.clone(),
        target_triple: opts.target_triple.clone(),
        sanitizers: opts.sanitizers.clone(),
    }
}

/// Probes the host toolchain with the caller's compiler override.
fn discover_driver(opts: &NativeBuildOptions) -> DiagnosticResult<ToolchainDriver> {
    ToolchainDriver::discover(ToolchainOptions {
        cc_override: opts.cc_override.clone(),
        linker_override: opts.linker_override.clone(),
        sysroot: opts.sysroot.clone(),
        target_triple_override: opts.target_triple.clone(),
    })
}

// --- offline_info_fn ---
/// The build info of a pure text form: nothing was compiled, linked or archived.
fn offline_info(
    out_path: &Path,
    emit: EmitKind,
    text: String,
    zero_runtime: bool,
) -> NativeBuildInfo {
    NativeBuildInfo {
        exe_path: out_path.to_path_buf(),
        llvm_ir: text,
        runtime_archives: Vec::new(),
        zero_runtime,
        toolchain_fingerprint: String::new(),
        artifact_path: out_path.to_path_buf(),
        emit,
    }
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

    let sanitizers = crate::spi::validate_sanitizers(&opts.sanitizers)?;
    let san_csv = sanitizers.join(",");

    // 3. Toolchain driver + runtime archives.
    let driver = ToolchainDriver::discover(ToolchainOptions {
        cc_override: opts.cc_override.clone(),
        linker_override: opts.linker_override.clone(),
        sysroot: opts.sysroot.clone(),
        target_triple_override: opts.target_triple.clone(),
    })?;
    let mut runtime_archives: Vec<PathBuf> = Vec::new();
    for comp in &comps {
        let path = driver.ensure_runtime_object(
            *comp,
            &opts.cache_dir,
            opts.opt_level,
            opts.safety_checks,
            &sanitizers,
        )?;
        runtime_archives.push(path);
    }

    // 4. Per-module .o with Early Cutoff caching.
    let cg_opts = CodegenOptions {
        debug: opts.debug,
        safety_checks: opts.safety_checks,
        opt_level: opts.opt_level,
        sources: opts.sources.clone(),
        target_triple: opts.target_triple.clone(),
        sanitizers: sanitizers.clone(),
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
            "{module_digest}|llvm-ir|{}|{}|{}|{}|{}|san={san_csv}",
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
            let obj =
                driver.compile_ll_text_to_object(&ll, opts.opt_level, opts.debug, &sanitizers)?;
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
        &sanitizers,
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

// --- toolchain_forms_fn ---
// Toolchain form completion (`exe`/`cdylib`/`staticlib`/`obj`) and artifact
// writing, split out of `native_build_options.rs` to stay under the layout
// ratchet.

/// Completes a form that needs the toolchain: `obj` is the program object alone,
/// `staticlib` archives it, `exe` and `cdylib` link it with the runtime archives.
fn finish_toolchain_form(
    driver: &ToolchainDriver,
    emit: EmitKind,
    obj: &[u8],
    runtime_archives: &[PathBuf],
    out_path: &Path,
    opts: &NativeBuildOptions,
) -> DiagnosticResult<()> {
    let objects = [obj.to_vec()];
    let program_objects = objects.as_slice();
    match emit {
        EmitKind::Object => write_artifact(out_path, obj, "object"),
        EmitKind::StaticLib => driver
            .archive_staticlib(program_objects, out_path, &opts.cache_dir)
            .map(|_| ()),
        EmitKind::SharedLib => driver.link_shared(
            program_objects,
            runtime_archives,
            out_path,
            &opts.cache_dir,
            opts.debug,
            &opts.link_dirs,
            &opts.link_libs,
            &opts.sanitizers,
        ),
        EmitKind::Executable => driver.link_executable(
            program_objects,
            runtime_archives,
            out_path,
            &opts.cache_dir,
            opts.debug,
            &opts.link_dirs,
            &opts.link_libs,
            &opts.sanitizers,
        ),
        EmitKind::LlvmIr => {
            unreachable!("text emit forms are written before the toolchain runs")
        }
    }
}

/// Writes a text form to `path`; `form` names it in the failure message.
fn write_artifact(path: &Path, bytes: &[u8], form: &str) -> DiagnosticResult<()> {
    std::fs::write(path, bytes).map_err(|e| {
        native_codegen_error(
            "E-NATIVE-TOOLCHAIN-FAILED",
            format!("failed to write {form} `{}`: {e}", path.display()),
            "check output directory permissions",
        )
    })
}

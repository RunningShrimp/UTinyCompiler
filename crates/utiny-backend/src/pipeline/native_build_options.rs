use super::*;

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
pub(super) fn build_from_verified_ir(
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

pub(super) fn codegen_options(opts: &NativeBuildOptions) -> CodegenOptions {
    CodegenOptions {
        debug: opts.debug,
        safety_checks: opts.safety_checks,
        opt_level: opts.opt_level,
        sources: opts.sources.clone(),
        target_triple: opts.target_triple.clone(),
        sanitizers: opts.sanitizers.clone(),
    }
}

use super::toolchain_forms_fn::{finish_toolchain_form, write_artifact};

/// Probes the host toolchain with the caller's compiler override.
pub(super) fn discover_driver(opts: &NativeBuildOptions) -> DiagnosticResult<ToolchainDriver> {
    ToolchainDriver::discover(ToolchainOptions {
        cc_override: opts.cc_override.clone(),
        linker_override: opts.linker_override.clone(),
        sysroot: opts.sysroot.clone(),
        target_triple_override: opts.target_triple.clone(),
    })
}

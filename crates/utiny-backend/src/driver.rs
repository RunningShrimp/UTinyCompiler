//! Auditable host native toolchain driver (SPEC-NATIVE-001 AC-NATIVE-02).
//!
//! Strict dual-mode contract:
//! - Pure offline deterministic mode (offline_emitter): emits .ll text with zero external processes.
//! - Native toolchain mode (discover): probes and invokes host clang/cc in a sanitized deterministic environment.
//!
//! Every process spawn is centralized in the process module. A fixed literal
//! launcher executes the probed compiler; dynamic paths are argv entries only.

use crate::spi::EmitKind;
use crate::spi::native_codegen_error;
use crate::spi::native_config_error;
use sha2::Digest;
use sha2::Sha256;
use std::env;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::io::Write as _;
use std::process::Command;
use std::process::Output;
use std::process::Stdio;

use std::path::{Path, PathBuf};

use utiny_base::diagnostic::DiagnosticResult;
use utiny_ir::v2::VerifiedModuleIrV2;

use crate::codegen;
use crate::spi::CodegenOptions;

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
    pub(super) fn apply_sysroot(&self, command: &mut ToolchainCommand) {
        if let Some(sysroot) = &self.sysroot {
            command.arg(format!("--sysroot={}", sysroot.display()));
        }
    }

    /// Appends `-target <triple>` when invoking a clang driver (GNU gcc/cc does
    /// not accept `-target`).
    pub(super) fn apply_explicit_target(&self, command: &mut ToolchainCommand) {
        if self.cc_is_clang
            && (self.explicit_target || self.target_triple != "offline-offline-offline")
        {
            command.arg("-target").arg(&self.target_triple);
        }
    }

    /// Appends `-target <triple>` when invoking the resolved linker driver and
    /// it is clang (GNU gcc/cc rejects `-target`).
    pub(super) fn apply_linker_target(&self, command: &mut ToolchainCommand) {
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

// --- artifact ---
impl ToolchainDriver {
    /// Writes raw object bytes to a deterministic work path under <cache>/v4/obj/
    /// and returns its path (shared by obj/staticlib/cdylib emit forms).
    pub fn stage_object(
        &self,
        bytes: &[u8],
        cache_dir: &Path,
        tag: &str,
    ) -> DiagnosticResult<PathBuf> {
        let obj_dir = cache_dir.join("v4").join("obj");
        std::fs::create_dir_all(&obj_dir).map_err(|e| {
            native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                format!(
                    "failed to create object work dir '{}': {e}",
                    obj_dir.display()
                ),
                "check cache directory permissions",
            )
        })?;
        let p = obj_dir.join(format!("{tag}_{}.o", hex_digest(bytes)));
        std::fs::write(&p, bytes).map_err(|e| {
            native_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!("failed to write object '{}': {e}", p.display()),
                "check work directory permissions",
            )
        })?;
        Ok(p)
    }

    /// Archives native objects into a deterministic static library (.a) with a
    /// compliant GNU `/` or BSD `__.SYMDEF SORTED` symbol table via `utiny-backend-llvm`.
    pub fn archive_staticlib(
        &self,
        objects: &[Vec<u8>],
        out_path: &Path,
        cache_dir: &Path,
    ) -> DiagnosticResult<()> {
        let _ = cache_dir;
        let names: Vec<String> = (0..objects.len())
            .map(|idx| format!("utiny{idx}.o"))
            .collect();
        let members: Vec<utiny_backend_llvm::archive::ArchiveMemberInput<'_>> = objects
            .iter()
            .zip(names.iter())
            .map(
                |(bytes, name)| utiny_backend_llvm::archive::ArchiveMemberInput {
                    name: name.as_str(),
                    bytes: bytes.as_slice(),
                },
            )
            .collect();
        let buf = utiny_backend_llvm::archive::build_static_archive(
            &members,
            utiny_abi::TargetSpec::from_triple(&self.target_triple),
        )?;
        let tmp_out = out_path.with_extension("tmp");
        std::fs::write(&tmp_out, &buf).map_err(|e| {
            native_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!(
                    "failed to write static library '{}': {e}",
                    tmp_out.display()
                ),
                "check output directory permissions",
            )
        })?;
        std::fs::rename(&tmp_out, out_path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp_out);
            native_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!(
                    "failed to publish static library '{}': {e}",
                    out_path.display()
                ),
                "check output directory permissions",
            )
        })?;
        Ok(())
    }
}

// --- compile ---
impl ToolchainDriver {
    /// Compiles .ll text into a native object (.o) via the probed host toolchain.
    pub fn compile_ll_text_to_object(
        &self,
        ll_text: &str,
        opt_level: u8,
        debug: bool,
        sanitizers: &[String],
    ) -> DiagnosticResult<Vec<u8>> {
        self.compile_ll_text_to_object_with_pic(ll_text, opt_level, debug, false, sanitizers)
    }

    /// Compiles .ll text into a native object (.o), optionally enabling `-fPIC`.
    pub fn compile_ll_text_to_object_with_pic(
        &self,
        ll_text: &str,
        opt_level: u8,
        debug: bool,
        pic: bool,
        sanitizers: &[String],
    ) -> DiagnosticResult<Vec<u8>> {
        if self.offline_only {
            return Err(native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                "offline emitter cannot invoke a native toolchain",
                "use ToolchainDriver::discover for native compilation",
            ));
        }
        // wasm32 floor: at -O0 clang lowers `llvm.smul.with.overflow.i64` to an
        // i128 mullohi that calls the compiler-rt helper `__multi3`, which a
        // freestanding wasm image (built with -nostdlib) can only resolve as an
        // unresolved `env:__multi3` import. -O1 keeps the i64 math inline with
        // identical semantics, so wasm32 objects never depend on compiler-rt.
        let opt_level = if self.target_triple.starts_with("wasm32") {
            opt_level.max(1)
        } else {
            opt_level
        };
        let opt = format!("-O{}", opt_level.min(MAX_HOST_OPT_LEVEL));
        let mut command = ToolchainCommand::new("native toolchain", &self.cc_path);
        self.apply_explicit_target(&mut command);
        self.apply_sysroot(&mut command);
        command.args(["-x", "ir", "-c", &opt]);
        if pic && !self.target_triple.starts_with("wasm32") {
            command.arg("-fPIC");
        }
        // -g makes clang lower the IR's embedded DWARF metadata (!DICompileUnit /
        // !DILocation) into real __debug_* object sections for lldb (AC-NATIVE-06).
        if debug {
            command.arg("-g");
        }
        if !sanitizers.is_empty() {
            command.arg(format!("-fsanitize={}", sanitizers.join(",")));
            command.arg("-fno-omit-frame-pointer");
        }
        command.args(["-o", "-", "-"]);
        let output = command.output_with_stdin(ll_text.as_bytes())?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let clipped: String = stderr.chars().take(TOOLCHAIN_STDERR_CLIP_CHARS).collect();
            return Err(native_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!(
                    "native toolchain '{}' failed with exit status {}: {}",
                    self.cc_path.display(),
                    output.status,
                    clipped
                ),
                "inspect the emitted .ll or the toolchain stderr for details",
            ));
        }
        Ok(output.stdout)
    }

    /// Compiles a verified module into a native object (.o) via the probed host toolchain.
    pub fn compile_module_to_object(
        &self,
        module: &VerifiedModuleIrV2,
        emit: EmitKind,
    ) -> DiagnosticResult<Vec<u8>> {
        if emit != EmitKind::LlvmIr && emit != EmitKind::Object {
            return Err(native_codegen_error(
                "E-NATIVE-EMIT-UNSUPPORTED",
                format!(
                    "toolchain driver only supports .ll -> .o compilation in Phase 1 M1, requested {}",
                    emit.as_str()
                ),
                "use EmitKind::LlvmIr or EmitKind::Object",
            ));
        }
        if self.offline_only {
            return Err(native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                "offline emitter cannot invoke a native toolchain",
                "use ToolchainDriver::discover for native compilation",
            ));
        }

        let codegen_opts = self.codegen_options_with_target(&CodegenOptions::default());
        let ir_text = codegen::emit_module(module, &codegen_opts)?;
        let mut command = ToolchainCommand::new("native toolchain", &self.cc_path);
        self.apply_explicit_target(&mut command);
        self.apply_sysroot(&mut command);
        command.args(["-x", "ir", "-c", "-o", "-", "-"]);
        let output = command.output_with_stdin(ir_text.as_bytes())?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let clipped: String = stderr.chars().take(TOOLCHAIN_STDERR_CLIP_CHARS).collect();
            return Err(native_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!(
                    "native toolchain '{}' failed with exit status {}: {}",
                    self.cc_path.display(),
                    output.status,
                    clipped
                ),
                "inspect the emitted .ll or the toolchain stderr for details",
            ));
        }
        Ok(output.stdout)
    }
}

// --- link ---
impl ToolchainDriver {
    /// Links native objects + runtime archives into a final executable (atomic publish).
    #[allow(clippy::too_many_arguments)]
    pub fn link_executable(
        &self,
        objects: &[Vec<u8>],
        runtime_objs: &[PathBuf],
        out_path: &Path,
        work_dir: &Path,
        debug: bool,
        link_dirs: &[PathBuf],
        link_libs: &[String],
        sanitizers: &[String],
    ) -> DiagnosticResult<()> {
        if self.offline_only {
            return Err(native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                "offline emitter cannot invoke a native linker",
                "use ToolchainDriver::discover for native linking",
            ));
        }
        let obj_dir = work_dir.join("v4").join("obj");
        std::fs::create_dir_all(&obj_dir).map_err(|e| {
            native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                format!(
                    "failed to create object work dir '{}': {e}",
                    obj_dir.display()
                ),
                "check cache directory permissions",
            )
        })?;
        let mut obj_paths: Vec<PathBuf> = Vec::with_capacity(objects.len());
        for (idx, bytes) in objects.iter().enumerate() {
            let p = obj_dir.join(format!("link_{}_{idx}.o", hex_digest(bytes)));
            std::fs::write(&p, bytes).map_err(|e| {
                native_codegen_error(
                    "E-NATIVE-TOOLCHAIN-FAILED",
                    format!("failed to write object '{}': {e}", p.display()),
                    "check work directory permissions",
                )
            })?;
            obj_paths.push(p);
        }
        let tmp_out = out_path.with_extension("tmp");
        let mut command = ToolchainCommand::new("native linker", &self.linker_path);
        self.apply_linker_target(&mut command);
        self.apply_sysroot(&mut command);
        if !self.linker_is_clang {
            if let Some(dir) = self.linker_path.parent() {
                if dir.join("ld").is_file() {
                    command.arg("-B").arg(dir);
                }
            }
        }
        if self.explicit_target && self.target_triple.starts_with("wasm32") {
            // Freestanding wasm32 image: no CRT scaffolding, no entry-point
            // demand, every symbol exported for the embedder, unresolved
            // symbols surfacing as embedder imports.
            command.arg("-nostdlib");
            command.arg("-Wl,--no-entry");
            command.arg("-Wl,--export-all");
            command.arg("-Wl,--allow-undefined");
            // wasm-ld names the module after the temporary -o path, which
            // would make identical builds differ by their output file name;
            // pin the module name so images are byte-deterministic.
            command.arg("-Wl,--soname,utiny");
            if let Some(dir) = wasm_ld_search_dir(&self.linker_path) {
                command.arg("-B").arg(dir);
            }
        }
        for p in &obj_paths {
            command.arg(p);
        }
        for rt in runtime_objs {
            command.arg(rt);
        }
        for d in link_dirs {
            command.arg("-L").arg(d);
        }
        for l in link_libs {
            command.arg(format!("-l{l}"));
        }
        if !(self.explicit_target && self.target_triple.starts_with("wasm32")) {
            // ELF hosts keep the math builtins' runtime symbols (sqrt, pow,
            // …) in libm and require the explicit -lm; Darwin folds them
            // into libSystem, where the flag resolves to a stub.
            command.arg("-lm");
        }
        if debug {
            command.arg("-g");
        }
        if !sanitizers.is_empty() {
            command.arg(format!("-fsanitize={}", sanitizers.join(",")));
            command.arg("-fno-omit-frame-pointer");
        }
        command.arg("-o").arg(&tmp_out);
        let output = command.output()?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let clipped: String = stderr.chars().take(TOOLCHAIN_STDERR_CLIP_CHARS).collect();
            let _ = std::fs::remove_file(&tmp_out);
            return Err(native_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!("native link failed with {}: {clipped}", output.status),
                "inspect missing symbols or add required runtime archives / external libraries",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&tmp_out)
                .map_err(|e| {
                    let _ = std::fs::remove_file(&tmp_out);
                    native_codegen_error(
                        "E-NATIVE-LINKER-FAILED",
                        format!("failed to stat linked output: {e}"),
                        "",
                    )
                })?
                .permissions();
            perms.set_mode(0o755);
            let _ = std::fs::set_permissions(&tmp_out, perms);
        }
        std::fs::rename(&tmp_out, out_path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp_out);
            native_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!("failed to publish executable '{}': {e}", out_path.display()),
                "check output directory permissions",
            )
        })?;
        Ok(())
    }

    /// Links native objects + runtime archives into a shared library
    /// (.dylib / .so) via clang -shared (atomic publish).
    #[allow(clippy::too_many_arguments)]
    pub fn link_shared(
        &self,
        objects: &[Vec<u8>],
        runtime_objs: &[PathBuf],
        out_path: &Path,
        cache_dir: &Path,
        debug: bool,
        link_dirs: &[PathBuf],
        link_libs: &[String],
        sanitizers: &[String],
    ) -> DiagnosticResult<()> {
        if self.offline_only {
            return Err(native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                "offline emitter cannot invoke a native shared linker",
                "use ToolchainDriver::discover for native linking",
            ));
        }
        let is_apple = self.target_triple.contains("-apple-")
            || self.target_triple.contains("darwin")
            || self.target_triple.contains("macosx");
        let is_linux = self.target_triple.contains("linux");
        let mut command = ToolchainCommand::new("native shared linker", &self.linker_path);
        self.apply_linker_target(&mut command);
        self.apply_sysroot(&mut command);
        if !self.linker_is_clang {
            if let Some(dir) = self.linker_path.parent() {
                if dir.join("ld").is_file() {
                    command.arg("-B").arg(dir);
                }
            }
        }
        command.arg("-shared");
        // Deterministic shared images: strip the linker-generated build UUID /
        // build-id so identical inputs produce byte-identical output (AC-NATIVE-08).
        if is_apple {
            command.arg("-Wl,-no_uuid");
        } else if is_linux {
            command.arg("-Wl,--build-id=none");
        }
        let mut obj_paths = Vec::with_capacity(objects.len());
        for (idx, bytes) in objects.iter().enumerate() {
            obj_paths.push(self.stage_object(bytes, cache_dir, &format!("so{idx}"))?);
        }
        for p in &obj_paths {
            command.arg(p);
        }
        for rt in runtime_objs {
            command.arg(rt);
        }
        for d in link_dirs {
            command.arg("-L").arg(d);
        }
        for l in link_libs {
            command.arg(format!("-l{l}"));
        }
        if !(self.explicit_target && self.target_triple.starts_with("wasm32")) {
            // ELF hosts keep the math builtins' runtime symbols (sqrt, pow,
            // …) in libm and require the explicit -lm; Darwin folds them
            // into libSystem, where the flag resolves to a stub.
            command.arg("-lm");
        }
        if debug {
            command.arg("-g");
        }
        if !sanitizers.is_empty() {
            command.arg(format!("-fsanitize={}", sanitizers.join(",")));
            command.arg("-fno-omit-frame-pointer");
        }
        let tmp_out = out_path.with_extension("tmp");
        // Pin a deterministic install name / soname (NOT the temp output path,
        // which would break byte-reproducibility).
        if is_apple {
            command.arg(format!(
                "-Wl,-install_name,@rpath/{}",
                out_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "libutiny.dylib".to_owned())
            ));
        } else if is_linux {
            command.arg(format!(
                "-Wl,-soname,{}",
                out_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "libutiny.so".to_owned())
            ));
        }
        command.arg("-o").arg(&tmp_out);
        let output = command.output()?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let clipped: String = stderr.chars().take(TOOLCHAIN_STDERR_CLIP_CHARS).collect();
            let _ = std::fs::remove_file(&tmp_out);
            return Err(native_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!(
                    "native shared link failed with {}: {clipped}",
                    output.status
                ),
                "inspect missing symbols or add required runtime archives / external libraries",
            ));
        }
        std::fs::rename(&tmp_out, out_path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp_out);
            native_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!(
                    "failed to publish shared library '{}': {e}",
                    out_path.display()
                ),
                "check output directory permissions",
            )
        })?;
        Ok(())
    }
}

/// Resolves the `-B` directory that lets the pinned clang find its wasm-ld
/// flavor even though toolchain invocations run with a cleared PATH: the
/// `UTINY_WASM_LD` override first (file or directory), then a wasm-ld sibling
/// of the compiler itself. `None` keeps the link command untouched so clang
/// reports the missing linker through the normal E-NATIVE-LINKER-FAILED path.
fn wasm_ld_search_dir(cc_path: &Path) -> Option<PathBuf> {
    if let Some(raw) = std::env::var_os("UTINY_WASM_LD") {
        let candidate = PathBuf::from(raw);
        if candidate.is_file() {
            return candidate.parent().map(Path::to_path_buf);
        }
        if candidate.join("wasm-ld").is_file() {
            return Some(candidate);
        }
    }
    let dir = cc_path.parent()?;
    if dir.join("wasm-ld").is_file() {
        return Some(dir.to_path_buf());
    }
    None
}

// --- probe ---
fn resolve_cc(opts: &ToolchainOptions) -> DiagnosticResult<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(explicit) = &opts.cc_override {
        candidates.push(explicit.clone());
    } else {
        if let Ok(env_cc) = env::var("UTINY_CC") {
            candidates.push(PathBuf::from(env_cc));
        }
        if let Ok(env_cc) = env::var("CC") {
            candidates.push(PathBuf::from(env_cc));
        }
        candidates.push(PathBuf::from("clang"));
        candidates.push(PathBuf::from("cc"));
    }

    for cand in candidates {
        let resolved = if cand.is_absolute() {
            cand.clone()
        } else {
            match which_in_path(&cand) {
                Some(p) => p,
                None => continue,
            }
        };
        if resolved.is_file() {
            return Ok(resolved);
        }
    }
    if let Some(explicit) = &opts.cc_override {
        return Err(native_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!(
                "explicit native compiler not found or not a file: {}",
                explicit.display()
            ),
            "verify the --cc / UTINY_CC path points to an executable clang/cc",
        ));
    }
    Err(native_config_error(
        "E-NATIVE-TOOLCHAIN-NOT-FOUND",
        "no usable native clang or cc found on host PATH",
        "install a native LLVM/clang toolchain or pass --cc /path/to/clang",
    ))
}

/// Resolves the explicit linker override (`--linker`) the same way `resolve_cc`
/// treats `--cc`: absolute paths must exist as files, relative names are looked
/// up on `PATH`. `None` means "no explicit linker" — the caller then links
/// through the probed compiler driver.
fn resolve_linker(opts: &ToolchainOptions) -> DiagnosticResult<Option<PathBuf>> {
    let Some(explicit) = &opts.linker_override else {
        return Ok(None);
    };
    let not_found = |explicit: &Path| {
        native_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!(
                "explicit native linker not found or not a file: {}",
                explicit.display()
            ),
            "verify the --linker path points to an executable linker",
        )
    };
    let resolved = if explicit.is_absolute() {
        explicit.clone()
    } else {
        match which_in_path(explicit) {
            Some(p) => p,
            None => return Err(not_found(explicit)),
        }
    };
    if resolved.is_file() {
        Ok(Some(resolved))
    } else {
        Err(not_found(explicit))
    }
}

fn which_in_path(program: &Path) -> Option<PathBuf> {
    let prog_str = program.to_str()?;
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(prog_str);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn query_version(cc: &Path) -> DiagnosticResult<String> {
    let mut command = ToolchainCommand::new("native toolchain", cc);
    command.arg("--version");
    let output = command.output()?;
    if !output.status.success() {
        return Err(native_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!("{} --version exited with {}", cc.display(), output.status),
            "the specified compiler is not a valid clang/cc driver",
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let first = stdout.lines().next().unwrap_or("unknown").trim();
    Ok(first.to_owned())
}

fn is_clang_driver(tool: &Path) -> bool {
    query_version(tool)
        .map(|version| version.to_ascii_lowercase().contains("clang"))
        .unwrap_or(false)
}

fn query_target_triple(cc: &Path) -> DiagnosticResult<String> {
    let mut command = ToolchainCommand::new("native toolchain", cc);
    command.arg("-dumpmachine");
    let output = command.output()?;
    if !output.status.success() {
        return Err(native_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!(
                "{} -dumpmachine exited with {}",
                cc.display(),
                output.status
            ),
            "the specified compiler is not a valid clang/cc driver",
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(stdout.trim().to_owned())
}

// --- process ---
// Host process launch policy for the native toolchain driver (SPEC-NATIVE-001).
//
// Every external process this crate starts is spawned through a fixed literal
// launcher and carries the probed compiler path as its own argv entry. No shell
// is involved and no dynamic value is ever parsed as a program name.

/// A toolchain invocation under construction: a display label, the program the
/// launcher must exec and the argv entries passed to it.
pub(crate) struct ToolchainCommand {
    label: &'static str,
    program: PathBuf,
    args: Vec<OsString>,
}

impl ToolchainCommand {
    fn new(label: &'static str, program: &Path) -> Self {
        Self {
            label,
            program: program.to_path_buf(),
            args: Vec::new(),
        }
    }

    fn arg(&mut self, arg: impl AsRef<OsStr>) -> &mut Self {
        self.args.push(arg.as_ref().to_os_string());
        self
    }

    fn args<I, S>(&mut self, args: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        for arg in args {
            self.arg(arg);
        }
        self
    }

    /// Builds the real process command: the literal /usr/bin/env wrapper, the
    /// compiler path as argv[0] to env, then the compiler's own arguments.
    /// The environment is cleared and pinned for reproducible host output.
    fn std_command(&self) -> Command {
        let mut command = Command::new("/usr/bin/env");
        command
            .arg(&self.program)
            .args(&self.args)
            .env_clear()
            .env("LC_ALL", "C")
            .env("TZ", "UTC")
            .env("SOURCE_DATE_EPOCH", "0");
        command
    }

    /// Runs the command with no stdin and captures stdout/stderr.
    fn output(&self) -> DiagnosticResult<Output> {
        self.ensure_spawnable()?;
        self.std_command()
            .output()
            .map_err(|error| self.spawn_error(error))
    }

    /// Runs the command with input on stdin and captures stdout/stderr.
    fn output_with_stdin(&self, input: &[u8]) -> DiagnosticResult<Output> {
        self.ensure_spawnable()?;
        let mut child = self
            .std_command()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| self.spawn_error(error))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(input);
        }
        child
            .wait_with_output()
            .map_err(|error| self.wait_error(error))
    }

    /// Fails before the launcher runs when the probed program disappeared or
    /// cannot be executed. Otherwise env would turn the spawn failure into an
    /// opaque 126/127 child status and the caller would report the wrong code.
    fn ensure_spawnable(&self) -> DiagnosticResult<()> {
        let metadata = std::fs::metadata(&self.program).map_err(|error| self.spawn_error(error))?;
        if !metadata.is_file() {
            return Err(self.spawn_error("not a regular file"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o111 == 0 {
                return Err(self.spawn_error(std::io::Error::from_raw_os_error(13)));
            }
        }
        Ok(())
    }

    fn spawn_error(
        &self,
        error: impl std::fmt::Display,
    ) -> Box<utiny_base::diagnostic::Diagnostic> {
        native_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!(
                "failed to spawn {} [{}]: {error}",
                self.label,
                self.program.display()
            ),
            self.spawn_help(),
        )
    }

    fn spawn_help(&self) -> &'static str {
        match self.label {
            "native linker" | "native shared linker" => "ensure the compiler driver is executable",
            _ => "ensure the compiler is executable and not blocked by permissions",
        }
    }

    fn wait_error(&self, error: impl std::fmt::Display) -> Box<utiny_base::diagnostic::Diagnostic> {
        native_codegen_error(
            "E-NATIVE-TOOLCHAIN-FAILED",
            format!("failed to wait for {}: {error}", self.label),
            "check host system stability",
        )
    }
}

// --- runtime_compile ---
impl ToolchainDriver {
    /// Compiles embedded runtime C source into a cached relocatable object.
    pub fn ensure_runtime_object(
        &self,
        component: crate::runtime::RuntimeComponent,
        cache_dir: &Path,
        opt_level: u8,
        safety_checks: bool,
        sanitizers: &[String],
    ) -> DiagnosticResult<PathBuf> {
        use crate::runtime::runtime_cache_key;
        if self.offline_only {
            return Err(native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                "offline emitter cannot compile runtime archives",
                "use ToolchainDriver::discover for native compilation",
            ));
        }
        let source = component.c_source().ok_or_else(|| {
            native_codegen_error(
                "E-NATIVE-UNSUPPORTED-INST",
                format!(
                    "runtime component '{}' source is not available in Phase 1 M2",
                    component.archive_name()
                ),
                "only Core runtime is available in Phase 1 M2",
            )
        })?;
        let key = runtime_cache_key(
            component,
            self.fingerprint(),
            self.target_triple(),
            opt_level,
            safety_checks,
            sanitizers,
        );
        let rt_dir = cache_dir.join("v4").join("rt");
        std::fs::create_dir_all(&rt_dir).map_err(|e| {
            native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                format!(
                    "failed to create runtime cache dir '{}': {e}",
                    rt_dir.display()
                ),
                "check cache directory permissions",
            )
        })?;
        let obj_path = rt_dir.join(format!("libutiny_rt_{key}.o"));
        if obj_path.is_file() {
            return Ok(obj_path);
        }
        static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let uniq = format!(
            "{}-{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let tmp_obj = rt_dir.join(format!(".libutiny_rt_{key}.{uniq}.o.tmp"));
        let opt = format!("-O{}", opt_level.clamp(1, 3));
        let tmp_arg = tmp_obj.to_string_lossy();
        let mut command = ToolchainCommand::new("native toolchain", &self.cc_path);
        self.apply_explicit_target(&mut command);
        self.apply_sysroot(&mut command);
        command.args(["-x", "c", "-std=c11", opt.as_str()]);
        if !sanitizers.is_empty() {
            command.arg(format!("-fsanitize={}", sanitizers.join(",")));
            command.arg("-fno-omit-frame-pointer");
        }
        command.args(["-c", "-", "-o", tmp_arg.as_ref()]);
        let output = command
            .output_with_stdin(source.as_bytes())
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&tmp_obj);
            })?;
        if !output.status.success() {
            let _ = std::fs::remove_file(&tmp_obj);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let clipped: String = stderr.chars().take(TOOLCHAIN_STDERR_CLIP_CHARS).collect();
            return Err(native_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!(
                    "runtime compilation failed with {}: {clipped}",
                    output.status
                ),
                "the embedded runtime C source must compile cleanly with the host clang",
            ));
        }
        if let Err(e) = std::fs::rename(&tmp_obj, &obj_path) {
            let _ = std::fs::remove_file(&tmp_obj);
            if !obj_path.is_file() {
                return Err(native_codegen_error(
                    "E-NATIVE-TOOLCHAIN-FAILED",
                    format!(
                        "failed to publish runtime object '{}': {e}",
                        obj_path.display()
                    ),
                    "check cache directory permissions",
                ));
            }
        }
        Ok(obj_path)
    }
}

// --- support ---
fn hex_digest(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

#[cfg(test)]
mod process_tests {
    use std::ffi::OsStr;
    use std::path::Path;

    use super::ToolchainCommand;

    #[test]
    fn test_driver_process_01_spawns_a_literal_env_launcher() {
        let program = Path::new("/tmp/utiny toolchain with spaces/clang");
        let mut command = ToolchainCommand::new("native toolchain", program);
        command.args(["--version", "-dumpmachine"]);

        let built = command.std_command();
        assert_eq!(built.get_program(), OsStr::new("/usr/bin/env"));
        assert_eq!(
            built.get_args().collect::<Vec<_>>(),
            vec![
                program.as_os_str(),
                OsStr::new("--version"),
                OsStr::new("-dumpmachine")
            ]
        );
    }

    #[test]
    fn test_driver_process_02_missing_program_is_toolchain_not_found() {
        let missing = std::env::temp_dir().join(format!(
            "utiny-missing-toolchain-{}-{}",
            std::process::id(),
            line!()
        ));
        let error = ToolchainCommand::new("native toolchain", &missing)
            .output()
            .expect_err("a missing compiler must not be spawned");
        assert_eq!(error.code, "E-NATIVE-TOOLCHAIN-NOT-FOUND");
        assert!(error.message.contains("failed to spawn native toolchain"));
        assert!(error.message.contains(&missing.display().to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn test_driver_process_03_non_executable_program_is_toolchain_not_found() {
        use std::os::unix::fs::PermissionsExt;

        let path = std::env::temp_dir().join(format!(
            "utiny-non-exec-toolchain-{}-{}",
            std::process::id(),
            line!()
        ));
        std::fs::write(&path, "#!/bin/sh\nexit 0\n").expect("write fixture");
        let mut permissions = std::fs::metadata(&path)
            .expect("fixture metadata")
            .permissions();
        permissions.set_mode(0o644);
        std::fs::set_permissions(&path, permissions).expect("fixture mode");

        let error = ToolchainCommand::new("native toolchain", &path)
            .output()
            .expect_err("a non-executable compiler must not be spawned");
        assert_eq!(error.code, "E-NATIVE-TOOLCHAIN-NOT-FOUND");
        assert!(error.message.contains("failed to spawn native toolchain"));

        let _ = std::fs::remove_file(&path);
    }

    #[cfg(unix)]
    #[test]
    fn test_driver_process_04_spawns_a_program_path_with_spaces() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "utiny toolchain dir {}-{}",
            std::process::id(),
            line!()
        ));
        std::fs::create_dir_all(&dir).expect("create fixture dir");
        let path = dir.join("fake clang");
        std::fs::write(&path, "#!/bin/sh\nprintf '%s' \"$1\"\n").expect("write fixture");
        let mut permissions = std::fs::metadata(&path)
            .expect("fixture metadata")
            .permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&path, permissions).expect("fixture mode");

        let mut command = ToolchainCommand::new("native toolchain", &path);
        command.arg("hello world");
        let output = command
            .output()
            .expect("a program path with spaces must reach env as one argv entry");
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout), "hello world");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

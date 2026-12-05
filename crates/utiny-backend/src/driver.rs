//! Auditable host native toolchain driver (`SPEC-NATIVE-001` AC-NATIVE-02).
//!
//! Strict dual-mode contract:
//! - **Pure offline deterministic mode** (`offline_emitter`): emits `.ll` text with zero external processes.
//! - **Native toolchain mode** (`discover`): probes and invokes host `clang`/`cc` in a sanitized deterministic environment.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};
use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::VerifiedModuleIrV2;

use crate::codegen;
use crate::spi::{CodegenOptions, EmitKind, native_codegen_error, native_config_error};

#[derive(Debug, Clone, Default)]
pub struct ToolchainOptions {
    pub cc_override: Option<PathBuf>,
    pub linker_override: Option<PathBuf>,
    pub sysroot: Option<PathBuf>,
    pub target_triple_override: Option<String>,
}

/// Highest `-O` level the host compiler is asked for.
const MAX_HOST_OPT_LEVEL: u8 = 3;
/// Longest toolchain stderr tail kept in a diagnostic message.
const TOOLCHAIN_STDERR_CLIP_CHARS: usize = 512;

#[derive(Debug, Clone)]
pub struct ToolchainDriver {
    cc_path: PathBuf,
    cc_version: String,
    target_triple: String,
    fingerprint: String,
    offline_only: bool,
}

impl ToolchainDriver {
    /// Creates a pure offline emitter that never invokes any external process.
    pub fn offline_emitter() -> Self {
        let fingerprint = hex_digest(b"utiny.offline.emitter.v1");
        Self {
            cc_path: PathBuf::from("/offline/none"),
            cc_version: "offline".to_owned(),
            target_triple: "offline-offline-offline".to_owned(),
            fingerprint,
            offline_only: true,
        }
    }

    /// Probes the host native toolchain (`clang` -> `cc` -> explicit override).
    pub fn discover(opts: ToolchainOptions) -> DiagnosticResult<Self> {
        let cc_path = resolve_cc(&opts)?;
        let cc_version = query_version(&cc_path)?;
        let target_triple = opts.target_triple_override.clone().unwrap_or_else(|| {
            query_target_triple(&cc_path).unwrap_or_else(|_| "unknown-unknown-unknown".to_owned())
        });

        let mut material = Vec::new();
        material.extend_from_slice(cc_path.to_string_lossy().as_bytes());
        material.push(0);
        material.extend_from_slice(cc_version.as_bytes());
        material.push(0);
        material.extend_from_slice(target_triple.as_bytes());
        let fingerprint = hex_digest(&material);

        Ok(Self {
            cc_path,
            cc_version,
            target_triple,
            fingerprint,
            offline_only: false,
        })
    }

    pub fn cc_path(&self) -> &Path {
        &self.cc_path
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

    /// Pure offline `.ll` text emission (never invokes external processes).
    pub fn emit_llvm_ir_text(&self, module: &VerifiedModuleIrV2) -> DiagnosticResult<String> {
        codegen::emit_module(module, &CodegenOptions::default())
    }

    /// Compiles `.ll` text into a native object (`.o`) via the probed host toolchain.
    pub fn compile_ll_text_to_object(
        &self,
        ll_text: &str,
        opt_level: u8,
        debug: bool,
    ) -> DiagnosticResult<Vec<u8>> {
        if self.offline_only {
            return Err(native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                "offline emitter cannot invoke a native toolchain",
                "use `ToolchainDriver::discover` for native compilation",
            ));
        }
        let opt = format!("-O{}", opt_level.min(3));
        let mut cmd = Command::new(&self.cc_path);
        cmd.args(["-x", "ir", "-c", &opt]);
        // `-g` makes clang lower the IR's embedded DWARF metadata (!DICompileUnit /
        // !DILocation) into real __debug_* object sections for lldb (AC-NATIVE-06).
        if debug {
            cmd.arg("-g");
        }
        cmd.args(["-o", "-", "-"])
            .env_clear()
            .env("LC_ALL", "C")
            .env("TZ", "UTC")
            .env("SOURCE_DATE_EPOCH", "0")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| {
            native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                format!(
                    "failed to spawn native toolchain `{}`: {e}",
                    self.cc_path.display()
                ),
                "ensure the compiler is executable and not blocked by permissions",
            )
        })?;
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write as _;
            let _ = stdin.write_all(ll_text.as_bytes());
        }
        let output = child.wait_with_output().map_err(|e| {
            native_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!("failed to wait for native toolchain: {e}"),
                "check host system stability",
            )
        })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let clipped: String = stderr.chars().take(512).collect();
            return Err(native_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!(
                    "native toolchain `{}` failed with exit status {}: {}",
                    self.cc_path.display(),
                    output.status,
                    clipped
                ),
                "inspect the emitted .ll or the toolchain stderr for details",
            ));
        }
        Ok(output.stdout)
    }

    /// Compiles C11 source text into a native object (`.o`) via the probed host
    /// toolchain (`c11-emit` backend).
    pub fn compile_c_text_to_object(
        &self,
        c_text: &str,
        opt_level: u8,
        debug: bool,
    ) -> DiagnosticResult<Vec<u8>> {
        if self.offline_only {
            return Err(native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                "offline emitter cannot invoke a native toolchain",
                "use `ToolchainDriver::discover` for native compilation",
            ));
        }
        let cmd = self.c11_compile_command(opt_level, debug);
        let output = self.run_with_stdin(cmd, c_text.as_bytes())?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let clipped: String = stderr.chars().take(TOOLCHAIN_STDERR_CLIP_CHARS).collect();
            return Err(native_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!(
                    "native toolchain `{}` failed with exit status {}: {}",
                    self.cc_path.display(),
                    output.status,
                    clipped
                ),
                "inspect the emitted C (`--emit c11`) or the toolchain stderr for details",
            ));
        }
        Ok(output.stdout)
    }

    /// Builds, without spawning it, the sanitized compiler invocation for C11 text.
    ///
    /// `-fno-strict-aliasing` keeps the type-punned load and store traffic the LIR
    /// emits conforming whatever C type it is read back through; `-fwrapv` pins
    /// signed overflow to two's-complement wrapping, which is what unchecked signed
    /// arithmetic means in the LIR.
    fn c11_compile_command(&self, opt_level: u8, debug: bool) -> Command {
        let opt = format!("-O{}", opt_level.min(MAX_HOST_OPT_LEVEL));
        // Process spawns in this crate start a fixed literal program and carry every
        // dynamic value as its own argv entry (no shell); the probed compiler path is
        // therefore an argument of `env`, which execs it with the environment below.
        let mut cmd = Command::new("/usr/bin/env");
        cmd.arg(&self.cc_path).args([
            "-x",
            "c",
            "-std=c11",
            "-c",
            &opt,
            "-fno-strict-aliasing",
            "-fwrapv",
        ]);
        if debug {
            cmd.arg("-g");
        }
        cmd.args(["-o", "-", "-"])
            .env_clear()
            .env("LC_ALL", "C")
            .env("TZ", "UTC")
            .env("SOURCE_DATE_EPOCH", "0")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        cmd
    }

    /// Spawns a prepared toolchain command, feeds `input` on stdin and collects
    /// its output.
    fn run_with_stdin(
        &self,
        mut cmd: Command,
        input: &[u8],
    ) -> DiagnosticResult<std::process::Output> {
        let mut child = cmd.spawn().map_err(|e| {
            native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                format!(
                    "failed to spawn native toolchain `{}`: {e}",
                    self.cc_path.display()
                ),
                "ensure the compiler is executable and not blocked by permissions",
            )
        })?;
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write as _;
            let _ = stdin.write_all(input);
        }
        child.wait_with_output().map_err(|e| {
            native_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!("failed to wait for native toolchain: {e}"),
                "check host system stability",
            )
        })
    }

    /// Compiles embedded runtime C source into a cached relocatable object.
    pub fn ensure_runtime_object(
        &self,
        component: crate::runtime::RuntimeComponent,
        cache_dir: &Path,
        opt_level: u8,
        safety_checks: bool,
    ) -> DiagnosticResult<PathBuf> {
        use crate::runtime::runtime_cache_key;
        if self.offline_only {
            return Err(native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                "offline emitter cannot compile runtime archives",
                "use `ToolchainDriver::discover` for native compilation",
            ));
        }
        let source = component.c_source().ok_or_else(|| {
            native_codegen_error(
                "E-NATIVE-UNSUPPORTED-INST",
                format!(
                    "runtime component `{}` source is not available in Phase 1 M2",
                    component.archive_name()
                ),
                "only `Core` runtime is available in Phase 1 M2",
            )
        })?;
        let key = runtime_cache_key(
            component,
            self.fingerprint(),
            self.target_triple(),
            opt_level,
            safety_checks,
        );
        let rt_dir = cache_dir.join("v4").join("rt");
        std::fs::create_dir_all(&rt_dir).map_err(|e| {
            native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                format!(
                    "failed to create runtime cache dir `{}`: {e}",
                    rt_dir.display()
                ),
                "check cache directory permissions",
            )
        })?;
        let obj_path = rt_dir.join(format!("libutiny_rt_{key}.o"));
        if obj_path.is_file() {
            return Ok(obj_path);
        }
        let src_path = rt_dir.join(format!("libutiny_rt_{key}.c"));
        std::fs::write(&src_path, source).map_err(|e| {
            native_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!(
                    "failed to write runtime source `{}`: {e}",
                    src_path.display()
                ),
                "check cache directory permissions",
            )
        })?;
        let tmp_obj = rt_dir.join(format!(".libutiny_rt_{key}.o.tmp"));
        let opt = format!("-O{}", opt_level.clamp(1, 3));
        let output = Command::new(&self.cc_path)
            .args([
                "-std=c11",
                &opt,
                "-c",
                src_path.to_string_lossy().as_ref(),
                "-o",
                tmp_obj.to_string_lossy().as_ref(),
            ])
            .env_clear()
            .env("LC_ALL", "C")
            .env("TZ", "UTC")
            .env("SOURCE_DATE_EPOCH", "0")
            .output()
            .map_err(|e| {
                native_config_error(
                    "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                    format!("failed to spawn native toolchain: {e}"),
                    "ensure the compiler is executable",
                )
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let clipped: String = stderr.chars().take(512).collect();
            return Err(native_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!(
                    "runtime compilation failed with {}: {clipped}",
                    output.status
                ),
                "the embedded runtime C source must compile cleanly with the host clang",
            ));
        }
        std::fs::rename(&tmp_obj, &obj_path).map_err(|e| {
            native_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!(
                    "failed to publish runtime object `{}`: {e}",
                    obj_path.display()
                ),
                "check cache directory permissions",
            )
        })?;
        Ok(obj_path)
    }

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
    ) -> DiagnosticResult<()> {
        if self.offline_only {
            return Err(native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                "offline emitter cannot invoke a native linker",
                "use `ToolchainDriver::discover` for native linking",
            ));
        }
        let obj_dir = work_dir.join("v4").join("obj");
        std::fs::create_dir_all(&obj_dir).map_err(|e| {
            native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                format!(
                    "failed to create object work dir `{}`: {e}",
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
                    format!("failed to write object `{}`: {e}", p.display()),
                    "check work directory permissions",
                )
            })?;
            obj_paths.push(p);
        }
        let tmp_out = out_path.with_extension("tmp");
        let mut cmd = Command::new(&self.cc_path);
        for p in &obj_paths {
            cmd.arg(p);
        }
        for rt in runtime_objs {
            cmd.arg(rt);
        }
        for d in link_dirs {
            cmd.arg("-L").arg(d);
        }
        for l in link_libs {
            cmd.arg(format!("-l{l}"));
        }
        if debug {
            cmd.arg("-g");
        }
        cmd.arg("-o").arg(&tmp_out);
        cmd.env_clear()
            .env("LC_ALL", "C")
            .env("TZ", "UTC")
            .env("SOURCE_DATE_EPOCH", "0");
        let output = cmd.output().map_err(|e| {
            native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                format!("failed to spawn native linker: {e}"),
                "ensure the compiler driver is executable",
            )
        })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let clipped: String = stderr.chars().take(512).collect();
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
            native_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!("failed to publish executable `{}`: {e}", out_path.display()),
                "check output directory permissions",
            )
        })?;
        Ok(())
    }

    /// Writes raw object bytes to a deterministic work path under `<cache>/v4/obj/`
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
                    "failed to create object work dir `{}`: {e}",
                    obj_dir.display()
                ),
                "check cache directory permissions",
            )
        })?;
        let p = obj_dir.join(format!("{tag}_{}.o", hex_digest(bytes)));
        std::fs::write(&p, bytes).map_err(|e| {
            native_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!("failed to write object `{}`: {e}", p.display()),
                "check work directory permissions",
            )
        })?;
        Ok(p)
    }

    /// Archives native objects into a deterministic static library (`.a`).
    ///
    /// Written by a pure-Rust `ar` writer (no external `ar` subprocess): host `ar`
    /// implementations differ in determinism (Apple/BSD `ar` stamps member mtimes;
    /// GNU needs `rcsD`; `llvm-ar` is not always on PATH). Writing the format
    /// directly guarantees byte-identical output — zero mtime/UID/GID + fixed mode
    /// for every member — giving a fully reproducible `.a` (AC-NATIVE-08).
    pub fn archive_staticlib(
        &self,
        objects: &[Vec<u8>],
        out_path: &Path,
        cache_dir: &Path,
    ) -> DiagnosticResult<()> {
        let _ = cache_dir;
        let mut buf: Vec<u8> =
            Vec::with_capacity(objects.iter().map(|o| o.len() + 62).sum::<usize>() + 8);
        buf.extend_from_slice(b"!<arch>\n");
        for (idx, bytes) in objects.iter().enumerate() {
            // Member name field: `name/ ` left-justified to 16 bytes.
            let name = format!("utiny{idx}.o/");
            let mut name_field = [b' '; 16];
            let nb = name.as_bytes();
            name_field[..nb.len().min(16)].copy_from_slice(&nb[..nb.len().min(16)]);
            buf.extend_from_slice(&name_field);
            // mtime "0", uid "0", gid "0", mode 100644, size, magic "`\n".
            buf.extend_from_slice(format!("{:<12}", "0").as_bytes());
            buf.extend_from_slice(format!("{:<6}", "0").as_bytes());
            buf.extend_from_slice(format!("{:<6}", "0").as_bytes());
            buf.extend_from_slice(format!("{:<8o}", 0o100644).as_bytes());
            buf.extend_from_slice(format!("{:<10}", bytes.len()).as_bytes());
            buf.extend_from_slice(b"`\n");
            buf.extend_from_slice(bytes);
            if bytes.len() % 2 == 1 {
                buf.push(b'\n');
            }
        }
        let tmp_out = out_path.with_extension("tmp");
        std::fs::write(&tmp_out, &buf).map_err(|e| {
            native_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!(
                    "failed to write static library `{}`: {e}",
                    tmp_out.display()
                ),
                "check output directory permissions",
            )
        })?;
        std::fs::rename(&tmp_out, out_path).map_err(|e| {
            native_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!(
                    "failed to publish static library `{}`: {e}",
                    out_path.display()
                ),
                "check output directory permissions",
            )
        })?;
        Ok(())
    }

    /// Links native objects + runtime archives into a shared library
    /// (`.dylib` / `.so`) via `clang -shared` (atomic publish).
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
    ) -> DiagnosticResult<()> {
        if self.offline_only {
            return Err(native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                "offline emitter cannot invoke a native shared linker",
                "use `ToolchainDriver::discover` for native linking",
            ));
        }
        let mut cmd = Command::new(&self.cc_path);
        cmd.arg("-shared");
        // Deterministic shared images: strip the linker-generated build UUID /
        // build-id so identical inputs produce byte-identical output (AC-NATIVE-08).
        #[cfg(target_os = "macos")]
        cmd.arg("-Wl,-no_uuid");
        #[cfg(target_os = "linux")]
        cmd.arg("-Wl,--build-id=none");
        let mut obj_paths = Vec::with_capacity(objects.len());
        for (idx, bytes) in objects.iter().enumerate() {
            obj_paths.push(self.stage_object(bytes, cache_dir, &format!("so{idx}"))?);
        }
        for p in &obj_paths {
            cmd.arg(p);
        }
        for rt in runtime_objs {
            cmd.arg(rt);
        }
        for d in link_dirs {
            cmd.arg("-L").arg(d);
        }
        for l in link_libs {
            cmd.arg(format!("-l{l}"));
        }
        if debug {
            cmd.arg("-g");
        }
        let tmp_out = out_path.with_extension("tmp");
        // Pin a deterministic install name (NOT the temp output path, which would
        // otherwise be embedded in `LC_ID_DYLIB` and break byte-reproducibility).
        #[cfg(target_os = "macos")]
        cmd.arg(format!(
            "-Wl,-install_name,@rpath/{}",
            out_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "libutiny.dylib".to_owned())
        ));
        cmd.arg("-o").arg(&tmp_out);
        cmd.env_clear()
            .env("LC_ALL", "C")
            .env("TZ", "UTC")
            .env("SOURCE_DATE_EPOCH", "0");
        let output = cmd.output().map_err(|e| {
            native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                format!("failed to spawn native shared linker: {e}"),
                "ensure the compiler driver is executable",
            )
        })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let clipped: String = stderr.chars().take(512).collect();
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
            native_codegen_error(
                "E-NATIVE-LINKER-FAILED",
                format!(
                    "failed to publish shared library `{}`: {e}",
                    out_path.display()
                ),
                "check output directory permissions",
            )
        })?;
        Ok(())
    }

    /// Compiles a verified module into a native object (`.o`) via the probed host toolchain.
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
                "use `ToolchainDriver::discover` for native compilation",
            ));
        }

        let ir_text = codegen::emit_module(module, &CodegenOptions::default())?;
        let mut cmd = Command::new(&self.cc_path);
        cmd.args(["-x", "ir", "-c", "-o", "-", "-"])
            .env_clear()
            .env("LC_ALL", "C")
            .env("TZ", "UTC")
            .env("SOURCE_DATE_EPOCH", "0")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());

        let mut child = cmd.spawn().map_err(|e| {
            native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                format!(
                    "failed to spawn native toolchain `{}`: {e}",
                    self.cc_path.display()
                ),
                "ensure the compiler is executable and not blocked by permissions",
            )
        })?;

        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write as _;
            let _ = stdin.write_all(ir_text.as_bytes());
        }
        let output = child.wait_with_output().map_err(|e| {
            native_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!("failed to wait for native toolchain: {e}"),
                "check host system stability",
            )
        })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let clipped: String = stderr.chars().take(512).collect();
            return Err(native_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!(
                    "native toolchain `{}` failed with exit status {}: {}",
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
            "verify the `--cc` / `UTINY_CC` path points to an executable clang/cc",
        ));
    }
    Err(native_config_error(
        "E-NATIVE-TOOLCHAIN-NOT-FOUND",
        "no usable native `clang` or `cc` found on host PATH",
        "install a native LLVM/clang toolchain or pass `--cc /path/to/clang`",
    ))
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
    let output = Command::new(cc)
        .arg("--version")
        .env_clear()
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| {
            native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                format!("failed to execute `{} --version`: {e}", cc.display()),
                "ensure the compiler binary is executable",
            )
        })?;
    if !output.status.success() {
        return Err(native_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!("`{} --version` exited with {}", cc.display(), output.status),
            "the specified compiler is not a valid clang/cc driver",
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let first = stdout.lines().next().unwrap_or("unknown").trim();
    Ok(first.to_owned())
}

fn query_target_triple(cc: &Path) -> DiagnosticResult<String> {
    let output = Command::new(cc)
        .arg("-dumpmachine")
        .env_clear()
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| {
            native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                format!("failed to execute `{} -dumpmachine`: {e}", cc.display()),
                "ensure the compiler binary is executable",
            )
        })?;
    if !output.status.success() {
        return Err(native_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!(
                "`{} -dumpmachine` exited with {}",
                cc.display(),
                output.status
            ),
            "the specified compiler is not a valid clang/cc driver",
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(stdout.trim().to_owned())
}

fn hex_digest(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

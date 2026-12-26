use std::path::{Path, PathBuf};

use utiny_base::diagnostic::DiagnosticResult;

use crate::spi::{native_codegen_error, native_config_error};

use super::process::ToolchainCommand;
use super::support::hex_digest;
use super::{TOOLCHAIN_STDERR_CLIP_CHARS, ToolchainDriver};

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

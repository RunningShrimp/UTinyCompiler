use std::path::{Path, PathBuf};

use utiny_base::diagnostic::DiagnosticResult;

use crate::spi::{native_codegen_error, native_config_error};

use super::process::ToolchainCommand;
use super::{TOOLCHAIN_STDERR_CLIP_CHARS, ToolchainDriver};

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

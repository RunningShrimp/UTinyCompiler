use std::path::{Path, PathBuf};

use utiny_core::diagnostic::DiagnosticResult;

use crate::spi::{native_codegen_error, native_config_error};

use super::process::ToolchainCommand;
use super::{TOOLCHAIN_STDERR_CLIP_CHARS, ToolchainDriver};

impl ToolchainDriver {
    /// Builds the fixed runtime-archive compile command: `-target` first, then
    /// the fixed flag set, then the caller's `--cc-arg` flags in order
    /// (FEAT-F-02) — so the runtime cache key, which binds the toolchain
    /// fingerprint, partitions on the very flags that shape this object.
    fn runtime_compile_command(&self, src: &Path, tmp_obj: &Path, opt: &str) -> ToolchainCommand {
        let src_arg = src.to_string_lossy();
        let tmp_arg = tmp_obj.to_string_lossy();
        let mut command = ToolchainCommand::new("native toolchain", &self.cc_path);
        self.apply_explicit_target(&mut command);
        command.args([
            "-std=c11",
            opt,
            "-c",
            src_arg.as_ref(),
            "-o",
            tmp_arg.as_ref(),
        ]);
        self.append_extra_cc_args(&mut command);
        command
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
        let src_path = rt_dir.join(format!("libutiny_rt_{key}.c"));
        std::fs::write(&src_path, source).map_err(|e| {
            native_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!(
                    "failed to write runtime source '{}': {e}",
                    src_path.display()
                ),
                "check cache directory permissions",
            )
        })?;
        let tmp_obj = rt_dir.join(format!(".libutiny_rt_{key}.o.tmp"));
        let opt = format!("-O{}", opt_level.clamp(1, 3));
        let output = self
            .runtime_compile_command(&src_path, &tmp_obj, &opt)
            .output()?;
        if !output.status.success() {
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
        std::fs::rename(&tmp_obj, &obj_path).map_err(|e| {
            native_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!(
                    "failed to publish runtime object '{}': {e}",
                    obj_path.display()
                ),
                "check cache directory permissions",
            )
        })?;
        Ok(obj_path)
    }
}

// TEST-NATIVE-CC-ARG-03d (FEAT-F-02): the on-demand runtime archive compile
// also receives the caller's `--cc-arg` flags, appended in order after the
// fixed arguments and `-target`.
#[cfg(test)]
mod cc_arg_runtime_tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_native_cc_arg_03d_runtime_command_appends_cc_args_in_order() {
        let driver = ToolchainDriver {
            cc_path: PathBuf::from("/usr/bin/clang"),
            linker_path: PathBuf::from("/usr/bin/clang"),
            cc_version: "utiny-test".to_owned(),
            target_triple: "x86_64-unknown-linux-gnu".to_owned(),
            explicit_target: true,
            fingerprint: "test-fingerprint".to_owned(),
            offline_only: false,
            extra_cc_args: vec!["-ffreestanding".to_owned(), "-mno-red-zone".to_owned()],
            freestanding: false,
        };
        let command = driver.runtime_compile_command(
            Path::new("cache/v4/rt/libutiny_rt_core_x.c"),
            Path::new("cache/v4/rt/.libutiny_rt_core_x.o.tmp"),
            "-O1",
        );
        let argv: Vec<&str> = command
            .argv()
            .iter()
            .map(|arg| arg.to_str().expect("utf8 argv"))
            .collect();
        assert_eq!(
            argv,
            vec![
                "-target",
                "x86_64-unknown-linux-gnu",
                "-std=c11",
                "-O1",
                "-c",
                "cache/v4/rt/libutiny_rt_core_x.c",
                "-o",
                "cache/v4/rt/.libutiny_rt_core_x.o.tmp",
                "-ffreestanding",
                "-mno-red-zone",
            ]
        );
    }
}

//! Preprocessed-assembly downstream compilation (`asm-emit` backend,
//! FEAT-F-04): the fixed `asm → .o` command and its `--cc-arg` passthrough,
//! split out of `compile.rs` to stay under the layout ratchet.

use utiny_core::diagnostic::DiagnosticResult;

use crate::spi::{native_codegen_error, native_config_error};

use super::process::ToolchainCommand;
use super::{MAX_HOST_OPT_LEVEL, TOOLCHAIN_STDERR_CLIP_CHARS, ToolchainDriver};

impl ToolchainDriver {
    /// Builds the fixed preprocessed-assembly `→ .o` command: `-target` first,
    /// then `-x assembler -c` plus `-O`/`-g`, then the caller's `--cc-arg`
    /// flags in order (FEAT-F-02/F-04). The text arrives on stdin, exactly as
    /// the asm-cpp frontend's preprocessor produced it.
    pub(super) fn asm_compile_command(&self, opt: &str, debug: bool) -> ToolchainCommand {
        let mut command = ToolchainCommand::new("native toolchain", &self.cc_path);
        self.apply_explicit_target(&mut command);
        command.args(["-x", "assembler", "-c", opt]);
        if debug {
            command.arg("-g");
        }
        command.args(["-o", "-", "-"]);
        self.append_extra_cc_args(&mut command);
        command
    }

    /// Assembles preprocessed `.S` text (stage-1 output of the `asm-cpp/0.1`
    /// pipeline) into a native object (.o) via the probed host toolchain
    /// (`asm-emit` backend, FEAT-F-04).
    pub fn compile_asm_text_to_object(
        &self,
        asm_text: &str,
        opt_level: u8,
        debug: bool,
    ) -> DiagnosticResult<Vec<u8>> {
        if self.offline_only {
            return Err(native_config_error(
                "E-NATIVE-TOOLCHAIN-NOT-FOUND",
                "offline emitter cannot invoke a native toolchain",
                "use ToolchainDriver::discover for native compilation",
            ));
        }
        let opt = format!("-O{}", opt_level.min(MAX_HOST_OPT_LEVEL));
        let output = self
            .asm_compile_command(&opt, debug)
            .output_with_stdin(asm_text.as_bytes())?;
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
                "inspect the emitted assembly (--emit asm) or the toolchain stderr for details",
            ));
        }
        Ok(output.stdout)
    }
}

// ============================================================================
// TEST-NATIVE-CC-ARG-03d/03e (FEAT-F-02/F-04): the preprocessed-assembly
// compile command carries the caller's `--cc-arg` flags, appended in command
// line order after the fixed arguments and `-target` (TEST-ASM-CPP-11 covers
// the end-to-end assembly; these pin the argv shape).
// ============================================================================
#[cfg(test)]
mod asm_cc_arg_command_tests {
    use super::*;
    use std::path::PathBuf;

    fn driver_with(cc_args: &[&str]) -> ToolchainDriver {
        ToolchainDriver {
            cc_path: PathBuf::from("/usr/bin/clang"),
            linker_path: PathBuf::from("/usr/bin/clang"),
            cc_version: "utiny-test".to_owned(),
            target_triple: "x86_64-unknown-linux-gnu".to_owned(),
            explicit_target: true,
            fingerprint: "test-fingerprint".to_owned(),
            offline_only: false,
            extra_cc_args: cc_args.iter().map(|arg| (*arg).to_owned()).collect(),
            freestanding: false,
        }
    }

    /// The full argv, space-joined (every asserted flag is space-free).
    fn line(command: &ToolchainCommand) -> String {
        command
            .argv()
            .iter()
            .map(|arg| arg.to_str().expect("utf8 argv"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    // TEST-NATIVE-CC-ARG-03d (FEAT-F-04): the preprocessed-assembly route
    // appends the caller's `--cc-arg` flags, in order, at the end of the argv.
    #[test]
    fn test_native_cc_arg_03d_asm_command_appends_cc_args_in_order() {
        let command =
            driver_with(&["-ffreestanding", "-mno-red-zone"]).asm_compile_command("-O0", false);
        assert_eq!(
            line(&command),
            "-target x86_64-unknown-linux-gnu -x assembler -c -O0 \
             -o - - -ffreestanding -mno-red-zone"
        );
    }

    // TEST-NATIVE-CC-ARG-03e (FEAT-F-04): without `--cc-arg` the assembly
    // command stays the fixed pre-F-04 list.
    #[test]
    fn test_native_cc_arg_03e_no_cc_args_keep_asm_command_fixed() {
        let asm = driver_with(&[]).asm_compile_command("-O2", true);
        assert_eq!(
            line(&asm),
            "-target x86_64-unknown-linux-gnu -x assembler -c -O2 -g -o - -"
        );
    }
}

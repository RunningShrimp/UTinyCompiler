use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::VerifiedModuleIrV2;

use crate::codegen;
use crate::spi::{CodegenOptions, EmitKind, native_codegen_error, native_config_error};

use super::process::ToolchainCommand;
use super::{MAX_HOST_OPT_LEVEL, TOOLCHAIN_STDERR_CLIP_CHARS, ToolchainDriver};

impl ToolchainDriver {
    /// Builds the fixed `.ll → .o` compile command: `-target` first, then the
    /// fixed flag set, then the caller's `--cc-arg` flags in order (FEAT-F-02).
    /// `-g` makes clang lower the IR's embedded DWARF metadata (!DICompileUnit /
    /// !DILocation) into real __debug_* object sections for lldb (AC-NATIVE-06).
    fn ll_compile_command(&self, opt: &str, debug: bool) -> ToolchainCommand {
        let mut command = ToolchainCommand::new("native toolchain", &self.cc_path);
        self.apply_explicit_target(&mut command);
        command.args(["-x", "ir", "-c", opt]);
        if debug {
            command.arg("-g");
        }
        command.args(["-o", "-", "-"]);
        self.append_extra_cc_args(&mut command);
        command
    }

    /// Builds the fixed `.c → .o` compile command: `-target` first, then the
    /// fixed flag set, then the caller's `--cc-arg` flags in order (FEAT-F-02).
    fn c_compile_command(&self, opt: &str, debug: bool) -> ToolchainCommand {
        let mut command = ToolchainCommand::new("native toolchain", &self.cc_path);
        self.apply_explicit_target(&mut command);
        command.args([
            "-x",
            "c",
            "-std=c11",
            "-c",
            opt,
            "-fno-strict-aliasing",
            "-fwrapv",
        ]);
        if self.freestanding && !self.extra_cc_args.iter().any(|a| a == "-ffreestanding") {
            command.arg("-ffreestanding");
        }
        if debug {
            command.arg("-g");
        }
        command.args(["-o", "-", "-"]);
        self.append_extra_cc_args(&mut command);
        command
    }

    /// Builds the fixed module `→ .o` compile command: `-target` first, then
    /// the fixed flag set, then the caller's `--cc-arg` flags (FEAT-F-02).
    fn module_compile_command(&self) -> ToolchainCommand {
        let mut command = ToolchainCommand::new("native toolchain", &self.cc_path);
        self.apply_explicit_target(&mut command);
        command.args(["-x", "ir", "-c", "-o", "-", "-"]);
        self.append_extra_cc_args(&mut command);
        command
    }

    /// Compiles .ll text into a native object (.o) via the probed host toolchain.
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
        let output = self
            .ll_compile_command(&opt, debug)
            .output_with_stdin(ll_text.as_bytes())?;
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

    /// Compiles C11 source text into a native object (.o) via the probed host
    /// toolchain (c11-emit backend).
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
                "use ToolchainDriver::discover for native compilation",
            ));
        }
        let opt = format!("-O{}", opt_level.min(MAX_HOST_OPT_LEVEL));
        // -fno-strict-aliasing keeps the type-punned load and store traffic the LIR
        // emits conforming whatever C type it is read back through; -fwrapv pins
        // signed overflow to two's-complement wrapping, which is what unchecked signed
        // arithmetic means in the LIR.
        let output = self
            .c_compile_command(&opt, debug)
            .output_with_stdin(c_text.as_bytes())?;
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
                "inspect the emitted C (--emit c11) or the toolchain stderr for details",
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
        let output = self
            .module_compile_command()
            .output_with_stdin(ir_text.as_bytes())?;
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

#[cfg(test)]
mod freestanding_command_tests;

// ============================================================================
// TEST-NATIVE-CC-ARG-03 (FEAT-F-02): downstream compile command construction
// with the caller's `--cc-arg` flags. The flags are appended, in command line
// order, after the fixed arguments and `-target`; link commands never receive
// them (see `driver/link.rs`, which never calls `append_extra_cc_args`).
// ============================================================================
#[cfg(test)]
mod cc_arg_command_tests {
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

    // TEST-NATIVE-CC-ARG-03a: the C11 route appends the flags in order after
    // the fixed arguments and `-target`.
    #[test]
    fn test_native_cc_arg_03a_c_command_appends_cc_args_in_order() {
        let command =
            driver_with(&["-ffreestanding", "-mno-red-zone"]).c_compile_command("-O0", false);
        assert_eq!(
            line(&command),
            "-target x86_64-unknown-linux-gnu -x c -std=c11 -c -O0 \
             -fno-strict-aliasing -fwrapv -o - - -ffreestanding -mno-red-zone"
        );
    }

    // TEST-NATIVE-CC-ARG-03b: the verified-IR route behaves the same.
    #[test]
    fn test_native_cc_arg_03b_ll_command_appends_cc_args_in_order() {
        let command = driver_with(&["-DPROBE_B=1", "-DPROBE_A=1"]).ll_compile_command("-O2", true);
        assert_eq!(
            line(&command),
            "-target x86_64-unknown-linux-gnu -x ir -c -O2 -g -o - - \
             -DPROBE_B=1 -DPROBE_A=1"
        );
    }

    // TEST-NATIVE-CC-ARG-03c: without `--cc-arg` the commands stay identical
    // to the pre-F-02 fixed argument lists (zero regression on host builds).
    #[test]
    fn test_native_cc_arg_03c_no_cc_args_keep_fixed_commands() {
        let c = driver_with(&[]).c_compile_command("-O1", true);
        assert_eq!(
            line(&c),
            "-target x86_64-unknown-linux-gnu -x c -std=c11 -c -O1 \
             -fno-strict-aliasing -fwrapv -g -o - -"
        );
        let ll = driver_with(&[]).ll_compile_command("-O3", false);
        assert_eq!(
            line(&ll),
            "-target x86_64-unknown-linux-gnu -x ir -c -O3 -o - -"
        );
    }
}

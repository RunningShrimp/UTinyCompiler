use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::VerifiedModuleIrV2;

use crate::codegen;
use crate::spi::{CodegenOptions, EmitKind, native_codegen_error, native_config_error};

use super::process::ToolchainCommand;
use super::{MAX_HOST_OPT_LEVEL, TOOLCHAIN_STDERR_CLIP_CHARS, ToolchainDriver};

impl ToolchainDriver {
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
        let mut command = ToolchainCommand::new("native toolchain", &self.cc_path);
        self.apply_explicit_target(&mut command);
        command.args(["-x", "ir", "-c", &opt]);
        // -g makes clang lower the IR's embedded DWARF metadata (!DICompileUnit /
        // !DILocation) into real __debug_* object sections for lldb (AC-NATIVE-06).
        if debug {
            command.arg("-g");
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
        let mut command = ToolchainCommand::new("native toolchain", &self.cc_path);
        self.apply_explicit_target(&mut command);
        command.args([
            "-x",
            "c",
            "-std=c11",
            "-c",
            &opt,
            "-fno-strict-aliasing",
            "-fwrapv",
        ]);
        if debug {
            command.arg("-g");
        }
        command.args(["-o", "-", "-"]);
        let output = command.output_with_stdin(c_text.as_bytes())?;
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
        let mut command = ToolchainCommand::new("native toolchain", &self.cc_path);
        self.apply_explicit_target(&mut command);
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

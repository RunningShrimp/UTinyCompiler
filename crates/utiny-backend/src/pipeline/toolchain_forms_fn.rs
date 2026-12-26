//! Toolchain form completion (`exe`/`cdylib`/`staticlib`/`obj`) and artifact
//! writing, split out of `native_build_options.rs` to stay under the layout
//! ratchet.

use std::path::{Path, PathBuf};

use utiny_core::diagnostic::DiagnosticResult;

use crate::driver::ToolchainDriver;
use crate::spi::{EmitKind, native_codegen_error};

use super::native_build_options::NativeBuildOptions;

/// Completes a form that needs the toolchain: `obj` is the program object alone,
/// `staticlib` archives it, `exe` and `cdylib` link it with the runtime archives.
pub(super) fn finish_toolchain_form(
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
pub(super) fn write_artifact(path: &Path, bytes: &[u8], form: &str) -> DiagnosticResult<()> {
    std::fs::write(path, bytes).map_err(|e| {
        native_codegen_error(
            "E-NATIVE-TOOLCHAIN-FAILED",
            format!("failed to write {form} `{}`: {e}", path.display()),
            "check output directory permissions",
        )
    })
}

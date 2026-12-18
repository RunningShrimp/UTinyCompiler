//! Per-module `.o` cache shared by the modular executable pipeline
//! (`build_native_modular`, AC-NATIVE-08) and the unlinked entry-less emission
//! (AC-NATIVE-12). One cache, one key material: `(module_ir_digest, backend_id,
//! target_triple, opt_level, debug, safety_checks, toolchain_fingerprint)`.

use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::VerifiedModuleIrV2;

use crate::driver::ToolchainDriver;
use crate::pipeline::native_build_options::NativeBuildOptions;
use crate::spi::native_codegen_error;

/// Compiles (or reuses) the cached per-module object. `compile` is only invoked
/// on a cache miss; the published object is written atomically (tmp + rename).
pub(super) fn cached_module_object(
    backend_id: &str,
    driver: &ToolchainDriver,
    module: &VerifiedModuleIrV2,
    opts: &NativeBuildOptions,
    obj_dir: &Path,
    compile: impl FnOnce() -> DiagnosticResult<Vec<u8>>,
) -> DiagnosticResult<(Vec<u8>, PathBuf)> {
    let m = module.module();
    // module_ir_digest covers the FULL module (private bodies included), so a
    // private edit changes the key while an unchanged module keeps it.
    let module_bytes = serde_json::to_vec(m).expect("ModuleIrV2 serializable for digest");
    let module_digest = format!("{:x}", Sha256::digest(&module_bytes));
    let key_material = format!(
        "{module_digest}|{backend_id}|{}|{}|{}|{}|{}|{}",
        driver.target_triple(),
        opts.opt_level,
        opts.debug,
        opts.safety_checks,
        driver.fingerprint(),
        // W5-U (AC-INC-05): a different compiler build must not reuse cached
        // objects, even when the module IR bytes are unchanged.
        utiny_core::source::compiler_identity()
    );
    let key = format!("{:x}", Sha256::digest(key_material.as_bytes()));
    let obj_path = obj_dir.join(format!("mod_{key}.o"));
    if obj_path.is_file() {
        let bytes = fs::read(&obj_path).map_err(|e| {
            native_codegen_error(
                "E-NATIVE-TOOLCHAIN-FAILED",
                format!("failed to read cached object `{}`: {e}", obj_path.display()),
                "check cache directory permissions",
            )
        })?;
        return Ok((bytes, obj_path));
    }
    let obj = compile()?;
    let tmp = obj_dir.join(format!(".mod_{key}.o.tmp"));
    fs::write(&tmp, &obj).map_err(|e| {
        native_codegen_error(
            "E-NATIVE-TOOLCHAIN-FAILED",
            format!("failed to write object `{}`: {e}", tmp.display()),
            "check cache directory permissions",
        )
    })?;
    fs::rename(&tmp, &obj_path).map_err(|e| {
        native_codegen_error(
            "E-NATIVE-TOOLCHAIN-FAILED",
            format!("failed to publish object `{}`: {e}", obj_path.display()),
            "check cache directory permissions",
        )
    })?;
    Ok((obj, obj_path))
}

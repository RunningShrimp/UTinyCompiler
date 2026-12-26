use std::path::{Path, PathBuf};

use utiny_base::diagnostic::DiagnosticResult;

use crate::spi::{native_codegen_error, native_config_error};

use super::ToolchainDriver;
use super::support::hex_digest;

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

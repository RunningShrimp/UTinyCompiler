use std::path::{Path, PathBuf};

use utiny_core::diagnostic::DiagnosticResult;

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

    /// Archives native objects into a deterministic static library (.a).
    ///
    /// Written by a pure-Rust ar writer (no external ar subprocess): host ar
    /// implementations differ in determinism (Apple/BSD ar stamps member mtimes;
    /// GNU needs rcsD; llvm-ar is not always on PATH). Writing the format
    /// directly guarantees byte-identical output - zero mtime/UID/GID + fixed mode
    /// for every member - giving a fully reproducible .a (AC-NATIVE-08).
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
            // Member name field: name/ left-justified to 16 bytes.
            let name = format!("utiny{idx}.o/");
            let mut name_field = [b' '; 16];
            let nb = name.as_bytes();
            name_field[..nb.len().min(16)].copy_from_slice(&nb[..nb.len().min(16)]);
            buf.extend_from_slice(&name_field);
            // mtime "0", uid "0", gid "0", mode 100644, size, magic "\x60\n".
            buf.extend_from_slice(format!("{:<12}", "0").as_bytes());
            buf.extend_from_slice(format!("{:<6}", "0").as_bytes());
            buf.extend_from_slice(format!("{:<6}", "0").as_bytes());
            buf.extend_from_slice(format!("{:<8o}", 0o100644).as_bytes());
            buf.extend_from_slice(format!("{:<10}", bytes.len()).as_bytes());
            buf.extend_from_slice(b"\x60\n");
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

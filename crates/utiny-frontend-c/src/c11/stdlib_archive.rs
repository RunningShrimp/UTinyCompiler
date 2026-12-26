//! The self-compiled `libc-utiny` archive. It lives with the C frontend
//! because building it runs the C compiler; `utiny-stdlib` holds the sources.

use std::sync::OnceLock;

use utiny_base::workspace_model::TARGET_NATIVE;
use utiny_ir::v2::module::{
    LibraryArchive, ModuleIrV2, VerifiedLibraryArchive, verify_module_ir_v2,
};

use crate::c11::compile_single_tu_module;
use utiny_stdlib::c11_stdlib::{
    LIBC_CTYPE_SRC, LIBC_STDLIB_CORE_SRC, LIBC_STRING_SRC, build_libc_builtins_module,
};

/// Marks every libc-utiny export hidden (SPEC-ABI-001 6.4): the archive symbols
/// stay public for utiny module linking, but they are compiler support code and
/// never part of the program's C ABI surface. Without this, the whole-program
/// linker would wrap `ceil`/`malloc`/`putchar` as exported C ABI symbols even
/// though their bodies call the same-named host libc symbol.
fn hide_stdlib_surface(mut module: ModuleIrV2) -> ModuleIrV2 {
    for export in &mut module.exports {
        export.is_hidden = true;
    }
    module
}

/// Returns the deterministic self-compiled `libc-utiny` `.utlib` archive (compiled once per process).
pub fn c11_stdlib_archive() -> &'static VerifiedLibraryArchive {
    static ARCHIVE: OnceLock<VerifiedLibraryArchive> = OnceLock::new();
    ARCHIVE.get_or_init(|| {
        let m_str = verify_module_ir_v2(hide_stdlib_surface(
            compile_single_tu_module(
                "libc.string",
                LIBC_STRING_SRC,
                TARGET_NATIVE,
                "sha256:libc-utiny-v1",
            )
            .expect("compile libc.string"),
        ))
        .expect("verify libc.string");
        let m_ct = verify_module_ir_v2(hide_stdlib_surface(
            compile_single_tu_module(
                "libc.ctype",
                LIBC_CTYPE_SRC,
                TARGET_NATIVE,
                "sha256:libc-utiny-v1",
            )
            .expect("compile libc.ctype"),
        ))
        .expect("verify libc.ctype");
        let m_std = verify_module_ir_v2(hide_stdlib_surface(
            compile_single_tu_module(
                "libc.stdlib_core",
                LIBC_STDLIB_CORE_SRC,
                TARGET_NATIVE,
                "sha256:libc-utiny-v1",
            )
            .expect("compile libc.stdlib_core"),
        ))
        .expect("verify libc.stdlib_core");
        let m_bi = verify_module_ir_v2(hide_stdlib_surface(build_libc_builtins_module()))
            .expect("verify libc.builtins");
        let archive =
            LibraryArchive::from_modules("libc-utiny", "0.3.0", vec![m_str, m_ct, m_std, m_bi])
                .expect("pack libc-utiny");
        let bytes = archive.encode().expect("encode libc-utiny");
        LibraryArchive::decode_and_verify(&bytes).expect("decode libc-utiny")
    })
}

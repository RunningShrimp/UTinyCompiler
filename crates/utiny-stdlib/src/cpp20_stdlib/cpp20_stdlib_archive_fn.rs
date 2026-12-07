use super::*;

/// Marks every libcpp20-utiny export hidden (SPEC-ABI-001 6.4): the archive is
/// compiler support code. Its symbols stay linkable between utiny modules, but
/// they must not enter the program's C ABI surface -- a `putchar` wrapper would
/// redefine the host libc declaration that the internal body calls.
fn hide_stdlib_surface(mut module: ModuleIrV2) -> ModuleIrV2 {
    for export in &mut module.exports {
        export.is_hidden = true;
    }
    module
}

/// Returns the deterministic self-compiled `libcpp20-utiny` `.utlib` archive (compiled once per process).
pub fn cpp20_stdlib_archive() -> &'static VerifiedLibraryArchive {
    static ARCHIVE: OnceLock<VerifiedLibraryArchive> = OnceLock::new();
    ARCHIVE.get_or_init(|| {
        let m_bi = verify_module_ir_v2(hide_stdlib_surface(build_cpp20_builtins_module()))
            .expect("verify libcpp20.builtins");
        let archive = LibraryArchive::from_modules("libcpp20-utiny", "0.1.0", vec![m_bi])
            .expect("pack libcpp20-utiny");
        let bytes = archive.encode().expect("encode libcpp20-utiny");
        LibraryArchive::decode_and_verify(&bytes).expect("decode libcpp20-utiny")
    })
}

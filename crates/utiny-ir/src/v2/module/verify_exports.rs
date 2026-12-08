//! Static utiny.abi.v1 checks for the C ABI surface of public module exports.
//!
//! The export side mirrors the linker boundary rules for native imports:
//! symbol grammar and reserved prefixes (ABI-SYM-01/SYM-02), runtime-handle
//! escape (ABI-BOUND-10), slices and tagged enums by value (SLICE-02,
//! ABI-LAYOUT-07), multi-value returns (ABI-CC-06) and over-aligned
//! aggregates passed by value (ABI-LAYOUT-05).
//!
//! Module verification runs before header, manifest or codegen work starts, so
//! a public export that cannot cross the C ABI fails at check time with the
//! spec code and message instead of surfacing later as a backend or header
//! error. Hidden exports are compiler helpers: they keep their module link
//! name and never appear on the C ABI surface, so they are exempt.

use utiny_core::abi::{is_valid_c_symbol, reserved_export_prefix};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};

use crate::v2::inst::FunctionIrV2;
use crate::v2::types::TypeId;

use super::{ExportFunc, TypeTable};

pub(super) fn check_export_surface(table: &TypeTable, exp: &ExportFunc) -> DiagnosticResult<()> {
    if let Some(prefix) = reserved_export_prefix(&exp.symbol) {
        return Err(abi_mod_err(
            "E-ABI-SYMBOL-RESERVED",
            &format!(
                "public export symbol {:?} uses the reserved prefix {prefix:?} (ABI-SYM-02)",
                exp.symbol
            ),
            "rename the export; utiny_, utiny_rt_ and llvm. are reserved for compiler and runtime helpers",
        ));
    }
    if !is_valid_c_symbol(&exp.symbol) {
        return Err(abi_mod_err(
            "E-ABI-SYMBOL-INVALID",
            &format!(
                "public export symbol {:?} is not a valid C identifier (ABI-SYM-01)",
                exp.symbol
            ),
            "rename the export to match [A-Za-z_][A-Za-z0-9_]{0,254}",
        ));
    }
    if exp.results.len() > 1 {
        return Err(abi_mod_err(
            "E-ABI-TYPE-UNSUPPORTED",
            &format!(
                "public export {:?} returns {} values; multi-value returns are utiny-to-utiny only (ABI-CC-06)",
                exp.symbol,
                exp.results.len()
            ),
            "return one C-compatible value or an explicit out-parameter",
        ));
    }
    for (index, &param) in exp.params.iter().enumerate() {
        check_parameter(table, exp, index, param)?;
    }
    for (index, &result) in exp.results.iter().enumerate() {
        check_result(table, exp, index, result)?;
    }
    Ok(())
}

fn check_parameter(
    table: &TypeTable,
    exp: &ExportFunc,
    index: usize,
    ty: TypeId,
) -> DiagnosticResult<()> {
    if table.handle_escape(ty) {
        return Err(abi_mod_err(
            "E-ABI-HANDLE-ESCAPE",
            &format!(
                "public export {:?} parameter {index} exposes an utiny runtime handle across the C ABI boundary (ABI-BOUND-10)",
                exp.symbol
            ),
            "pass an opaque pointer to stable memory instead of a runtime handle",
        ));
    }
    if table.tagged_by_value(ty) {
        return Err(abi_mod_err(
            "E-ABI-TYPE-UNSUPPORTED",
            &format!(
                "public export {:?} parameter {index} passes a tagged enum by value across the C ABI boundary (ABI-LAYOUT-07)",
                exp.symbol
            ),
            "pass a pointer to the tagged enum or lower it to an explicit tag and payload",
        ));
    }
    if table.slice_by_value(ty) {
        return Err(abi_mod_err(
            "E-ABI-TYPE-UNSUPPORTED",
            &format!(
                "public export {:?} parameter {index} passes a slice by value; the 24-byte utiny_slice layout must not cross a non-utiny boundary (SLICE-02)",
                exp.symbol
            ),
            "pass a pointer to the slice or wait for the SLICE-02 boundary shim",
        ));
    }
    if let Some((align, size)) = table.over_aligned_by_value(ty) {
        return Err(abi_mod_err(
            "E-ABI-TYPE-UNSUPPORTED",
            &format!(
                "public export {:?} parameter {index} passes a {size}-byte aggregate by value with align {align} > 8 (ABI-LAYOUT-05)",
                exp.symbol
            ),
            "pass the over-aligned aggregate by pointer",
        ));
    }
    Ok(())
}

fn check_result(
    table: &TypeTable,
    exp: &ExportFunc,
    index: usize,
    ty: TypeId,
) -> DiagnosticResult<()> {
    if table.handle_escape(ty) {
        return Err(abi_mod_err(
            "E-ABI-HANDLE-ESCAPE",
            &format!(
                "public export {:?} result {index} exposes an utiny runtime handle across the C ABI boundary (ABI-BOUND-10)",
                exp.symbol
            ),
            "return an opaque pointer to stable memory instead of a runtime handle",
        ));
    }
    if table.tagged_by_value(ty) {
        return Err(abi_mod_err(
            "E-ABI-TYPE-UNSUPPORTED",
            &format!(
                "public export {:?} result {index} is a tagged enum returned by value (ABI-LAYOUT-07)",
                exp.symbol
            ),
            "return a pointer or an explicit tag and payload pair",
        ));
    }
    if table.slice_by_value(ty) {
        return Err(abi_mod_err(
            "E-ABI-TYPE-UNSUPPORTED",
            &format!(
                "public export {:?} result {index} is a slice by value; the 24-byte utiny_slice layout must not cross a non-utiny boundary (SLICE-02)",
                exp.symbol
            ),
            "return a pointer to the slice or wait for the SLICE-02 boundary shim",
        ));
    }
    if let Some((align, size)) = table.over_aligned_by_value(ty) {
        return Err(abi_mod_err(
            "E-ABI-TYPE-UNSUPPORTED",
            &format!(
                "public export {:?} result {index} is a {size}-byte aggregate by value with align {align} > 8 (ABI-LAYOUT-05)",
                exp.symbol
            ),
            "return a pointer to the over-aligned aggregate",
        ));
    }
    Ok(())
}

/// An ABI boundary error raised while verifying a module: same stage as the
/// linker boundary checker so diagnostics group under "link".
fn abi_mod_err(code: &str, message: &str, help: &str) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(code, message, help);
    diagnostic.stage = "link".to_owned();
    diagnostic
}

/// ABI-CC-10 (SPEC-ABI-001 7.6): rejects an exported function whose body
/// statically unwinds past the C ABI boundary at exception-handler depth 0.
/// The compiler's own rethrow tail for unmatched catch types runs inside an
/// active handler and is not statically decidable here, so it stays on the
/// SPEC runtime-guard TODO path.
pub(super) fn check_export_unwind_surface(
    function: &FunctionIrV2,
    symbol: &str,
) -> Result<(), Box<Diagnostic>> {
    if let Some(source) = crate::v2::unwind_scan::first_unwind_escape(function) {
        let mut diagnostic = abi_mod_err(
            "E-ABI-UNWIND-UNSUPPORTED",
            &format!(
                "public export {:?} can unwind out of the C ABI boundary with an exception at handler depth 0 (ABI-CC-10), at {}:{}:{}",
                symbol, source.file, source.start, source.end
            ),
            "catch the exception or convert it into an error-code result before the function is exported",
        );
        diagnostic.anchor = Some(format!("check:abi:unwind:{}", symbol));
        return Err(diagnostic);
    }
    Ok(())
}

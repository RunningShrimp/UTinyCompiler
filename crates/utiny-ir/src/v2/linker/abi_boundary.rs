//! Static utiny.abi.v1 checks for native-external imports.
//!
//! Implements the statically decidable subset of
//! docs/specs/SPEC-ABI-001-utiny-abi-v1.md for symbols that leave the utiny
//! world: C identifier grammar (ABI-SYM-01/SYM-07), runtime-handle escape
//! (ABI-BOUND-10), slices passed by value (SLICE-02), tagged enums passed by
//! value (ABI-LAYOUT-07) and multi-value returns (ABI-CC-06). Aggregate returns
//! above the 16-byte by-value limit are lowered through a hidden sret pointer
//! by the native backend (P3.1e), so they are legal here.

use utiny_core::abi::is_valid_c_symbol;

use super::*;

/// Runs every static boundary rule over the whole-program extern imports.
pub(super) fn check_extern_abi(program: &ProgramIrV2, bag: &mut DiagnosticBag) {
    for import in &program.extern_imports {
        if !is_valid_c_symbol(&import.symbol) {
            push(
                bag,
                "E-ABI-SYMBOL-INVALID",
                format!(
                    "external symbol {:?} is not a valid C identifier (ABI-SYM-01)",
                    import.symbol
                ),
                &import.source,
                format!("link:abi:symbol:{}", import.symbol),
                "declare the native symbol with an explicit C name matching [A-Za-z_][A-Za-z0-9_]*",
            );
            continue;
        }
        for (index, &ty) in import.params.iter().enumerate() {
            if program.type_table.handle_escape(ty) {
                push(
                    bag,
                    "E-ABI-HANDLE-ESCAPE",
                    format!(
                        "parameter {index} of {:?} passes an utiny runtime handle to native code (ABI-BOUND-10)",
                        import.symbol
                    ),
                    &import.source,
                    format!("link:abi:handle:{}:p{index}", import.symbol),
                    "handles such as Map, Chan, Interface, closure, DynValue, Rc or RefCell never cross the native boundary",
                );
            } else if program.type_table.tagged_by_value(ty) {
                push(
                    bag,
                    "E-ABI-TYPE-UNSUPPORTED",
                    format!(
                        "parameter {index} of {:?} passes a tagged enum by value across the native boundary (ABI-LAYOUT-07)",
                        import.symbol
                    ),
                    &import.source,
                    format!("link:abi:tagged:{}:p{index}", import.symbol),
                    "pass a pointer to the tagged enum or lower it to an explicit tag and payload",
                );
            } else if program.type_table.slice_by_value(ty) {
                push(
                    bag,
                    "E-ABI-TYPE-UNSUPPORTED",
                    format!(
                        "parameter {index} of {:?} passes a slice by value; the 24-byte utiny_slice layout must not cross a non-utiny boundary and the 16-byte {{ptr,len}} shim is not implemented (SLICE-02)",
                        import.symbol
                    ),
                    &import.source,
                    format!("link:abi:slice:{}:p{index}", import.symbol),
                    "pass a pointer to the slice or wait for the SLICE-02 boundary shim",
                );
            } else if let Some((align, size)) = program.type_table.over_aligned_by_value(ty) {
                push(
                    bag,
                    "E-ABI-TYPE-UNSUPPORTED",
                    format!(
                        "parameter {index} of {:?} passes a {size}-byte aggregate by value with align {align} > 8 (ABI-LAYOUT-05)",
                        import.symbol
                    ),
                    &import.source,
                    format!("link:abi:align:{}:p{index}", import.symbol),
                    "pass the over-aligned aggregate by pointer",
                );
            }
        }
        if import.results.len() > 1 {
            push(
                bag,
                "E-ABI-TYPE-UNSUPPORTED",
                format!(
                    "external function {:?} returns {} values; multi-value returns are utiny-to-utiny only (ABI-CC-06)",
                    import.symbol,
                    import.results.len()
                ),
                &import.source,
                format!("link:abi:multi:{}", import.symbol),
                "return one C-compatible value or an explicit out-parameter",
            );
            continue;
        }
        for (index, &ty) in import.results.iter().enumerate() {
            if program.type_table.handle_escape(ty) {
                push(
                    bag,
                    "E-ABI-HANDLE-ESCAPE",
                    format!(
                        "return value {index} of {:?} is an utiny runtime handle (ABI-BOUND-10)",
                        import.symbol
                    ),
                    &import.source,
                    format!("link:abi:handle:{}:r{index}", import.symbol),
                    "handles such as Map, Chan, Interface, closure, DynValue, Rc or RefCell never cross the native boundary",
                );
            } else if program.type_table.tagged_by_value(ty) {
                push(
                    bag,
                    "E-ABI-TYPE-UNSUPPORTED",
                    format!(
                        "return value {index} of {:?} is a tagged enum returned by value (ABI-LAYOUT-07)",
                        import.symbol
                    ),
                    &import.source,
                    format!("link:abi:tagged:{}:r{index}", import.symbol),
                    "return a pointer or an explicit tag and payload pair",
                );
            } else if program.type_table.slice_by_value(ty) {
                push(
                    bag,
                    "E-ABI-TYPE-UNSUPPORTED",
                    format!(
                        "return value {index} of {:?} is a slice by value; the 24-byte utiny_slice layout must not cross a non-utiny boundary and the 16-byte {{ptr,len}} shim is not implemented (SLICE-02)",
                        import.symbol
                    ),
                    &import.source,
                    format!("link:abi:slice:{}:r{index}", import.symbol),
                    "return a pointer to the slice or wait for the SLICE-02 boundary shim",
                );
            } else if let Some((align, size)) = program.type_table.over_aligned_by_value(ty) {
                push(
                    bag,
                    "E-ABI-TYPE-UNSUPPORTED",
                    format!(
                        "return value {index} of {:?} is a {size}-byte aggregate by value with align {align} > 8 (ABI-LAYOUT-05)",
                        import.symbol
                    ),
                    &import.source,
                    format!("link:abi:align:{}:r{index}", import.symbol),
                    "return a pointer to the over-aligned aggregate",
                );
            }
        }
    }
}

/// ABI-CC-10 (SPEC-ABI-001 7.6): an exception must not unwind out of a
/// public export. Scans every exported function for a statically decidable
/// escape at handler depth 0. The compiler's own rethrow tail for unmatched
/// catch types runs inside an active handler and is not statically
/// decidable here, so it stays on the SPEC runtime-guard TODO path.
pub(super) fn check_export_unwind(program: &ProgramIrV2, bag: &mut DiagnosticBag) {
    for (symbol, &fn_index) in &program.exports {
        let Some(function) = program.functions.get(fn_index) else {
            continue;
        };
        if let Some(source) = crate::v2::unwind_scan::first_unwind_escape(function) {
            push(
                bag,
                "E-ABI-UNWIND-UNSUPPORTED",
                format!(
                    "public export {:?} can unwind out of the utiny.abi.v1 boundary with an exception at handler depth 0 (ABI-CC-10)",
                    symbol
                ),
                &source,
                format!("link:abi:unwind:{}", symbol),
                "catch the exception or convert it into an error-code result inside the export wrapper before it reaches foreign code",
            );
        }
    }
}

fn push(
    bag: &mut DiagnosticBag,
    code: &str,
    message: String,
    source: &utiny_core::diagnostic::SourceSpan,
    anchor: String,
    help: &str,
) {
    let mut diagnostic =
        Diagnostic::user_source_with_span(code, "link", message, source.clone(), help);
    diagnostic.anchor = Some(anchor);
    bag.push_boxed(diagnostic);
}

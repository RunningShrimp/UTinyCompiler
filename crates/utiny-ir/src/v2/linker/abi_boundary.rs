//! Static utiny.abi.v1 checks for native-external imports.
//!
//! Implements the statically decidable subset of
//! docs/specs/SPEC-ABI-001-utiny-abi-v1.md for symbols that leave the utiny
//! world: C identifier grammar (ABI-SYM-01/SYM-07), runtime-handle escape
//! (ABI-BOUND-10), slices passed by value (SLICE-02), tagged enums passed by
//! value (ABI-LAYOUT-07) and multi-value returns (ABI-CC-06). Aggregate returns
//! above the 16-byte by-value limit are lowered through a hidden sret pointer
//! by the native backend (P3.1e), so they are legal here.

use std::collections::BTreeSet;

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
            let mut visited = BTreeSet::new();
            if handle_escape(&program.type_table, ty, &mut visited) {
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
            } else if tagged_by_value(&program.type_table, ty, &mut BTreeSet::new()) {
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
            } else if slice_by_value(&program.type_table, ty, &mut BTreeSet::new()) {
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
            let mut visited = BTreeSet::new();
            if handle_escape(&program.type_table, ty, &mut visited) {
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
            } else if tagged_by_value(&program.type_table, ty, &mut BTreeSet::new()) {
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
            } else if slice_by_value(&program.type_table, ty, &mut BTreeSet::new()) {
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

/// ABI-BOUND-10: runtime-owned handles must not reach non-utiny code. The scan
/// follows saved pointers because a pointer to a handle is still a handle in
/// the memory the native side receives. String and Slice are ABI-stable
/// values (SPEC-ABI-001 section 4.2) and are not handles here: a by-value slice
/// is caught by slice_by_value instead.
fn handle_escape(table: &TypeTable, ty: TypeId, visited: &mut BTreeSet<TypeId>) -> bool {
    if !visited.insert(ty) {
        return false;
    }
    match table.get(ty) {
        Some(
            TypeKind::Map { .. }
            | TypeKind::Chan { .. }
            | TypeKind::Interface { .. }
            | TypeKind::DynValue
            | TypeKind::Rc { .. }
            | TypeKind::RefCell { .. },
        ) => true,
        Some(TypeKind::Func { is_closure, .. }) => *is_closure,
        Some(TypeKind::Pointer { target, .. }) => handle_escape(table, *target, visited),
        Some(TypeKind::Array { elem, .. }) => handle_escape(table, *elem, visited),
        Some(TypeKind::Struct { fields, .. }) => fields
            .iter()
            .any(|field| handle_escape(table, field.ty, visited)),
        Some(TypeKind::Union { fields, .. }) => fields
            .iter()
            .any(|field| handle_escape(table, field.ty, visited)),
        Some(TypeKind::Named { underlying, .. }) => handle_escape(table, *underlying, visited),
        Some(TypeKind::TaggedEnum { variants, .. }) => variants.iter().any(|variant| {
            variant
                .payload
                .iter()
                .any(|&payload| handle_escape(table, payload, visited))
        }),
        _ => false,
    }
}

/// SLICE-02: a by-value slice hands the 24-byte utiny_slice layout to native
/// code, where the boundary representation is 16 bytes; the shim is not
/// implemented. A pointer to a slice is opaque and stays allowed.
fn slice_by_value(table: &TypeTable, ty: TypeId, visited: &mut BTreeSet<TypeId>) -> bool {
    if !visited.insert(ty) {
        return false;
    }
    match table.get(ty) {
        Some(TypeKind::Slice { .. }) => true,
        Some(TypeKind::Pointer { .. }) => false,
        Some(TypeKind::Array { elem, .. }) => slice_by_value(table, *elem, visited),
        Some(TypeKind::Struct { fields, .. }) => fields
            .iter()
            .any(|field| slice_by_value(table, field.ty, visited)),
        Some(TypeKind::Union { fields, .. }) => fields
            .iter()
            .any(|field| slice_by_value(table, field.ty, visited)),
        Some(TypeKind::Named { underlying, .. }) => slice_by_value(table, *underlying, visited),
        Some(TypeKind::TaggedEnum { variants, .. }) => variants.iter().any(|variant| {
            variant
                .payload
                .iter()
                .any(|&payload| slice_by_value(table, payload, visited))
        }),
        _ => false,
    }
}

/// ABI-LAYOUT-07 only forbids tagged enums passed by value: a pointer to one
/// is an opaque address and stays allowed.
fn tagged_by_value(table: &TypeTable, ty: TypeId, visited: &mut BTreeSet<TypeId>) -> bool {
    if !visited.insert(ty) {
        return false;
    }
    match table.get(ty) {
        Some(TypeKind::TaggedEnum { .. }) => true,
        Some(TypeKind::Pointer { .. }) => false,
        Some(TypeKind::Array { elem, .. }) => tagged_by_value(table, *elem, visited),
        Some(TypeKind::Struct { fields, .. }) => fields
            .iter()
            .any(|field| tagged_by_value(table, field.ty, visited)),
        Some(TypeKind::Union { fields, .. }) => fields
            .iter()
            .any(|field| tagged_by_value(table, field.ty, visited)),
        Some(TypeKind::Named { underlying, .. }) => tagged_by_value(table, *underlying, visited),
        _ => false,
    }
}

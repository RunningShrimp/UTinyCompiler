//! r18-c52: explicit LLVM-IR boundary for flexible-array static initializers
//! and byte-offset struct pointers. The llvm-ir route has no flex aggregate
//! or struct-member byte address lowering, so refusing keeps it from emitting
//! a wrong GEP or silently dropping the tail.

use std::collections::BTreeMap;

use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::types::{TypeId, TypeKind, TypeTable};

use crate::spi::native_codegen_error;

pub(super) fn reject_flex_agg() -> DiagnosticResult<String> {
    Err(native_codegen_error(
        "E-NATIVE-UNSUPPORTED-INST",
        "a flexible-array member initializer in a static global",
        "use the c11-emit backend for entry-less objects with flexible-array initializers",
    ))
}

pub(super) fn reject_struct_byte_ptr(
    table: &TypeTable,
    cell_tys: &BTreeMap<String, TypeId>,
    base: &str,
    elem_offset: i64,
) -> DiagnosticResult<()> {
    if elem_offset == 0 {
        return Ok(());
    }
    let Some(&base_ty) = cell_tys.get(base) else {
        return Ok(());
    };
    let Some(TypeKind::Struct { flex_member, .. }) = table.get(table.unwrap_named(base_ty)) else {
        return Ok(());
    };
    let detail = flex_member
        .as_ref()
        .map(|flex| {
            format!(
                " (flexible member `{}` at byte offset {})",
                flex.name, flex.byte_offset
            )
        })
        .unwrap_or_default();
    Err(native_codegen_error(
        "E-NATIVE-UNSUPPORTED-INST",
        format!(
            "a byte-offset pointer into struct cell `{base}`{detail} cannot be lowered to LLVM IR"
        ),
        "use the c11-emit backend for flexible-array member pointers; the llvm-ir route does not lower byte-offset struct pointers",
    ))
}

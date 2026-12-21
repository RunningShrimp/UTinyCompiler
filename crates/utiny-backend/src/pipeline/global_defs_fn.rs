//! Module-level global definitions for the entry-less emission (N-01b,
//! 2026-12-18, AC-NATIVE-12). The c11 frontend materializes every file-scope
//! global as a named `GlobalCell` initialized once by a synthetic
//! `__utiny_globals_init*` function that the linker prepends to the linked
//! entry. An entry-less module has no entry to prepend to, so this module
//! interprets those init functions as constant-expression programs and turns
//! each mutable cell into one module-level object with a **static
//! initializer** — exactly what a C compiler or LLVM would emit for the same
//! source-level definition.
//!
//! Scope: constant initializers only (scalar, aggregate, string literal,
//! pointer-to-cell, function address). A dynamic initializer (`int x = f();`)
//! cannot become a static initializer in C or LLVM, so it keeps the
//! historical refusal instead of silently producing a wrong product.
//!
//! N-03 (2026-12-18): the interpreter also recognizes `ConstFunc` (function
//! addresses), `MakeUnion`, and the `MarkReadonly`/volatile qualifiers; the
//! C renderer spells function-pointer declarators, unions and const/volatile
//! objects; and the nominal types (struct/union/enum) the data definitions
//! reference are re-emitted as C definitions (`type_defs_fn`). Const cells
//! additionally keep their per-function prologue replay: an immutable
//! private copy is observationally equivalent to the shared cell, and the
//! emitted definition is what other translation units link against.
//!
//! Split by responsibility (N-01c refactor, 2026-12-18): `global_const`
//! carries the data model, `c_render_fn` renders the C definitions,
//! `interp_fn`/`interp_value_fn` interpret the init programs, `type_defs_fn`
//! renders the nominal type definitions and `render_fn` assembles the data
//! section.

mod c_render_fn;
mod const_text_fn;
mod data_exports_fn;
mod def_order_fn;
mod flex_merge_fn;
mod global_const;
mod int_c_name_fn;
mod interp_fn;
mod interp_value_fn;
mod render_fn;
mod type_defs_fn;
mod type_flex_fn;

pub use c_render_fn::{c_pointee, is_function_pointee};
pub use const_text_fn::{float_value, render_c_def};
pub use data_exports_fn::apply_data_exports;
pub use global_const::{GlobalConst, GlobalDefIR, GlobalDefs};
pub use render_fn::render_module_data_defs;

use std::collections::{BTreeMap, BTreeSet};

use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::VerifiedModuleIrV2;
use utiny_ir::v2::types::{TypeId, TypeKind, TypeTable};

use crate::spi::native_codegen_error;
use interp_fn::Interp;

/// Interprets every `__utiny_globals_init*` function of the module as a
/// constant-expression program and returns the module-level global defs.
pub fn resolve_global_defs(module: &VerifiedModuleIrV2) -> DiagnosticResult<GlobalDefs> {
    let m = module.module();
    let is_public: BTreeMap<String, bool> = m
        .exports
        .iter()
        .map(|e| (e.symbol.clone(), e.is_public))
        .collect();
    // N-03: `ConstFunc` references module functions by index; the names feed
    // both the `FnAddr` constants and the emitted C names.
    let fn_names: Vec<String> = m.functions.iter().map(|f| f.name.clone()).collect();
    let mut defs: Vec<GlobalDefIR> = Vec::new();
    let mut lits: Vec<GlobalDefIR> = Vec::new();
    let mut absorbed = BTreeSet::new();
    let mut extern_refs: Vec<(String, TypeId)> = Vec::new();
    for f in &m.functions {
        if !f.name.starts_with("__utiny_globals_init") {
            continue;
        }
        let mut interp = Interp::default();
        let entry_idx = f.entry;
        for (bi, blk) in f.blocks.iter().enumerate() {
            if bi == entry_idx {
                interp.exec(&blk.instructions, &m.local_type_table, &fn_names)?;
            } else if !blk.instructions.is_empty() {
                return Err(dynamic_init(
                    "an initializer block with side effects outside the entry block",
                ));
            }
        }
        // Every referenced cell gets a definition; cells without a write in
        // the init program are zero-initialized (tentative C definition).
        for (name, ptr_ty) in &interp.cell_tys {
            let init = interp.writes.get(name).cloned().flatten();
            let is_public = *is_public.get(name).unwrap_or(&false);
            defs.push(GlobalDefIR {
                name: name.clone(),
                is_public,
                content_ty: pointee_of(&m.local_type_table, *ptr_ty)?,
                init,
                is_const: interp.readonly.contains(name),
                is_volatile: interp.volatile.contains(name),
            });
        }
        // W9M-3: the cells the program only references belong to another TU.
        extern_refs.extend(
            interp
                .extern_refs
                .iter()
                .map(|(name, ptr_ty)| (name.clone(), *ptr_ty)),
        );
        absorbed.insert(f.name.clone());
        // String literals allocate their backing storage on the VM heap; for
        // the entry-less emission they become private read-only objects.
        for (id, buf) in interp.heaps.iter().enumerate() {
            lits.push(GlobalDefIR {
                name: format!("utiny_lit{id}"),
                is_public: false,
                content_ty: buf.content_ty,
                init: buf.content.clone(),
                is_const: true,
                is_volatile: false,
            });
        }
    }
    Ok(GlobalDefs {
        defs,
        lits,
        absorbed,
        extern_refs,
    })
}

pub(super) fn pointee_of(table: &TypeTable, ptr_ty: TypeId) -> DiagnosticResult<TypeId> {
    let resolved = table.unwrap_named(ptr_ty);
    match table.get(resolved) {
        Some(TypeKind::Pointer { target, .. }) => Ok(*target),
        _ => Err(dynamic_init("a GlobalCell whose type is not a pointer")),
    }
}

pub(super) fn elem_of(table: &TypeTable, array_ty: TypeId) -> DiagnosticResult<TypeId> {
    let resolved = table.unwrap_named(array_ty);
    match table.get(resolved) {
        Some(TypeKind::Array { elem, .. }) => Ok(*elem),
        _ => Err(dynamic_init("a MakeArray over a non-array type")),
    }
}

pub(super) fn struct_field_tys(
    table: &TypeTable,
    struct_ty: TypeId,
) -> DiagnosticResult<Vec<TypeId>> {
    let resolved = table.unwrap_named(struct_ty);
    match table.get(resolved) {
        Some(TypeKind::Struct { fields, .. }) => Ok(fields.iter().map(|f| f.ty).collect()),
        _ => Err(dynamic_init("a MakeStruct over a non-struct type")),
    }
}

pub(super) fn dynamic_init(what: impl Into<String>) -> Box<utiny_core::diagnostic::Diagnostic> {
    native_codegen_error(
        "E-LIR-UNSUPPORTED-INST",
        format!(
            "a dynamic file-scope global initializer ({}); the entry-less emission needs constant initializers because C and LLVM static initialization cannot express anything else",
            what.into()
        ),
        "keep the global initializer constant, or provide an entry symbol so the VM/linker init chain can run",
    )
}

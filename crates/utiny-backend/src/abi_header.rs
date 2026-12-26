//! Deterministic `utiny_abi.h` generation (`SPEC-ABI-001` section 4.6,
//! ABI-LAYOUT-08).
//!
//! The header is a pure function of the verified module's public exports:
//! prototypes are sorted by symbol and function-pointer typedefs by a canonical
//! signature key, so the same module always produces the same bytes. The header
//! only spells types with a settled C representation; anything else becomes an
//! `E-ABI-*` diagnostic instead of a silently wrong prototype.

use std::collections::{BTreeMap, BTreeSet};

use utiny_abi::is_valid_c_symbol;
use utiny_base::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_ir::v2::{FloatWidth, TypeId, TypeKind, TypeTable, VerifiedModuleIrV2};

mod modules;
mod render;

pub use modules::emit_abi_header_for_modules;

pub const ABI_HEADER_NAME: &str = "utiny_abi.h";

/// Keeps the stage used by the linker boundary checker for the same codes.
pub(crate) fn abi_error(
    code: &str,
    message: impl Into<String>,
    help: impl Into<String>,
) -> Box<Diagnostic> {
    let mut diag = Diagnostic::project_config(code, message, help);
    diag.stage = "link".to_owned();
    diag
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Position {
    Param,
    Result,
}

/// Renders the C header for every public export of one verified module.
pub fn emit_abi_header(module: &VerifiedModuleIrV2) -> DiagnosticResult<String> {
    crate::abi_symbol_collision::ensure_unique_public_exports(std::slice::from_ref(module))?;
    let parts = modules::collect_module(module)?;
    Ok(render::render_header(&parts.typedefs, &parts.prototypes))
}

pub(crate) fn validate_symbol(symbol: &str) -> DiagnosticResult<()> {
    if is_valid_c_symbol(symbol) {
        Ok(())
    } else {
        Err(abi_error(
            "E-ABI-SYMBOL-INVALID",
            format!(
                "public export symbol {symbol:?} is not a C identifier of at most 255 bytes (ABI-SYM-01)"
            ),
            "rename the export to [A-Za-z_][A-Za-z0-9_]*",
        ))
    }
}

/// Validates one position of a public signature and returns its canonical key.
pub(crate) fn type_key(
    table: &TypeTable,
    ty: TypeId,
    position: Position,
    fn_types: &mut BTreeMap<String, TypeId>,
) -> DiagnosticResult<String> {
    let ty = resolved(table, ty);
    let Some(kind) = table.get(ty) else {
        return Err(abi_error(
            "E-ABI-TYPE-UNSUPPORTED",
            "type id out of bounds",
            "",
        ));
    };
    let key = match kind {
        TypeKind::Unit => {
            if position == Position::Param {
                return Err(abi_error(
                    "E-ABI-TYPE-UNSUPPORTED",
                    "Unit has no C representation as a parameter (ABI-LAYOUT-04)",
                    "remove the parameter or pass an explicit value",
                ));
            }
            "unit".to_owned()
        }
        TypeKind::Bool => "bool".to_owned(),
        TypeKind::Int { width, signed } => {
            format!("{}{}", if *signed { 'i' } else { 'u' }, width.bits())
        }
        TypeKind::Float { width } => match width {
            FloatWidth::F32 => "f32".to_owned(),
            FloatWidth::F64 => "f64".to_owned(),
        },
        TypeKind::Complex { elem } => match elem {
            FloatWidth::F32 => "c32".to_owned(),
            FloatWidth::F64 => "c64".to_owned(),
        },
        TypeKind::String => "string".to_owned(),
        TypeKind::Pointer { target, .. } => {
            if reaches_handle(table, *target, &mut BTreeSet::new()) {
                return Err(abi_error(
                    "E-ABI-HANDLE-ESCAPE",
                    "a pointer to a utiny runtime handle crosses the native ABI boundary (ABI-BOUND-10)",
                    "erase the pointer to void * before the native call",
                ));
            }
            "ptr".to_owned()
        }
        TypeKind::Func { is_closure, .. } => {
            if *is_closure {
                return Err(abi_error(
                    "E-ABI-HANDLE-ESCAPE",
                    "a closure is not a C function pointer (ABI-CC-11)",
                    "pass a plain function or an explicit function pointer",
                ));
            }
            let key = fn_signature_key(table, ty, fn_types)?;
            fn_types.entry(key.clone()).or_insert(ty);
            key
        }
        TypeKind::Slice { .. } => {
            return Err(abi_error(
                "E-ABI-TYPE-UNSUPPORTED",
                "a slice passed by value has no utiny.abi.v1 C representation until the SLICE-02 shim exists",
                "pass a pointer to the slice",
            ));
        }
        TypeKind::Array { .. } | TypeKind::Struct { .. } | TypeKind::Union { .. } => {
            return Err(abi_error(
                "E-ABI-CC-UNSUPPORTED",
                "a by-value aggregate needs a generated struct definition; the header emits scalars, String, pointers and function pointers for now",
                "pass a pointer to the aggregate",
            ));
        }
        TypeKind::TaggedEnum { .. } => {
            return Err(abi_error(
                "E-ABI-TYPE-UNSUPPORTED",
                "a tagged enum has no C equivalent and cannot cross the boundary by value (ABI-LAYOUT-07)",
                "pass a pointer to the tagged enum",
            ));
        }
        TypeKind::Map { .. }
        | TypeKind::Chan { .. }
        | TypeKind::Interface { .. }
        | TypeKind::DynValue
        | TypeKind::Rc { .. }
        | TypeKind::RefCell { .. } => {
            return Err(abi_error(
                "E-ABI-HANDLE-ESCAPE",
                "a utiny runtime handle crosses the native ABI boundary (ABI-BOUND-10)",
                "pass a pointer to a C-compatible representation",
            ));
        }
        TypeKind::Enum { .. } | TypeKind::Named { .. } => {
            unreachable!("unwrap_named resolves Enum and Named")
        }
    };
    Ok(key)
}

fn fn_signature_key(
    table: &TypeTable,
    ty: TypeId,
    fn_types: &mut BTreeMap<String, TypeId>,
) -> DiagnosticResult<String> {
    let Some(TypeKind::Func {
        params, results, ..
    }) = table.get(ty)
    else {
        return Err(abi_error(
            "E-ABI-TYPE-UNSUPPORTED",
            "expected a function type",
            "",
        ));
    };
    if results.len() > 1 {
        return Err(abi_error(
            "E-ABI-TYPE-UNSUPPORTED",
            "a function pointer with more than one result has no C representation (ABI-CC-06)",
            "return one value",
        ));
    }
    let mut params_key = Vec::with_capacity(params.len());
    for &param in params {
        params_key.push(type_key(table, param, Position::Param, fn_types)?);
    }
    let mut results_key = Vec::with_capacity(results.len());
    for &result in results {
        results_key.push(type_key(table, result, Position::Result, fn_types)?);
    }
    Ok(format!(
        "fn({})->({})",
        params_key.join(","),
        results_key.join(",")
    ))
}

pub(crate) fn resolved(table: &TypeTable, ty: TypeId) -> TypeId {
    table.unwrap_named(ty)
}

fn reaches_handle(table: &TypeTable, ty: TypeId, visited: &mut BTreeSet<TypeId>) -> bool {
    utiny_abi::type_reaches_handle(
        ty,
        visited,
        |id| {
            matches!(
                table.get(id),
                Some(
                    TypeKind::Map { .. }
                        | TypeKind::Chan { .. }
                        | TypeKind::Interface { .. }
                        | TypeKind::DynValue
                        | TypeKind::Rc { .. }
                        | TypeKind::RefCell { .. }
                ) | Some(TypeKind::Func {
                    is_closure: true,
                    ..
                })
            )
        },
        |id| match table.get(id) {
            Some(TypeKind::Pointer { target, .. }) => vec![*target],
            Some(TypeKind::Array { elem, .. }) => vec![*elem],
            Some(TypeKind::Struct { fields, .. }) => fields.iter().map(|f| f.ty).collect(),
            Some(TypeKind::Union { fields, .. }) => fields.iter().map(|f| f.ty).collect(),
            Some(TypeKind::Named { underlying, .. }) => vec![*underlying],
            Some(TypeKind::TaggedEnum { variants, .. }) => variants
                .iter()
                .flat_map(|v| v.payload.iter().copied())
                .collect(),
            _ => Vec::new(),
        },
    )
}

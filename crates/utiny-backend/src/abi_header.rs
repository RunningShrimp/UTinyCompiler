//! Deterministic `utiny_abi.h` generation (`SPEC-ABI-001` section 4.6,
//! ABI-LAYOUT-08).
//!
//! The header is a pure function of the verified module's public exports:
//! prototypes are sorted by symbol and function-pointer typedefs by a canonical
//! signature key, so the same module always produces the same bytes. The header
//! only spells types with a settled C representation; anything else becomes an
//! `E-ABI-*` diagnostic instead of a silently wrong prototype.

use std::collections::{BTreeMap, BTreeSet};

use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_ir::v2::{ExportFunc, FloatWidth, TypeId, TypeKind, TypeTable, VerifiedModuleIrV2};

mod render;

pub const ABI_HEADER_NAME: &str = "utiny_abi.h";

/// Keeps the stage used by the linker boundary checker for the same codes.
pub(super) fn abi_error(
    code: &str,
    message: impl Into<String>,
    help: impl Into<String>,
) -> Box<Diagnostic> {
    let mut diag = Diagnostic::project_config(code, message, help);
    diag.stage = "link".to_owned();
    diag
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Position {
    Param,
    Result,
}

/// Renders the C header for every public export of a verified module.
pub fn emit_abi_header(module: &VerifiedModuleIrV2) -> DiagnosticResult<String> {
    let m = module.module();
    let table = &m.local_type_table;
    let mut public: Vec<&ExportFunc> = m.exports.iter().filter(|e| e.is_public).collect();
    public.sort_by(|a, b| a.symbol.cmp(&b.symbol));
    let mut fn_types: BTreeMap<String, TypeId> = BTreeMap::new();
    for export in &public {
        validate_symbol(&export.symbol)?;
        for &param in &export.params {
            type_key(table, param, Position::Param, &mut fn_types)?;
        }
        match export.results.as_slice() {
            [] => {}
            [result] => {
                type_key(table, *result, Position::Result, &mut fn_types)?;
            }
            _ => {
                return Err(abi_error(
                    "E-ABI-TYPE-UNSUPPORTED",
                    format!(
                        "public export {:?} returns {} values; a C prototype has exactly one result (ABI-CC-06)",
                        export.symbol,
                        export.results.len()
                    ),
                    "return one value and pass the rest through pointer parameters",
                ));
            }
        }
    }
    for pair in public.windows(2) {
        if pair[0].symbol == pair[1].symbol {
            return Err(abi_error(
                "E-ABI-SYMBOL-INVALID",
                format!(
                    "public export symbol {:?} is exported twice (ABI-SYM-06)",
                    pair[0].symbol
                ),
                "give each public export a unique symbol",
            ));
        }
    }
    let fn_names = fn_types
        .iter()
        .map(|(key, &ty)| (ty, render::fn_name(key)))
        .collect();
    render::render(table, &public, &fn_names)
}

fn validate_symbol(symbol: &str) -> DiagnosticResult<()> {
    let bytes = symbol.as_bytes();
    let valid = !bytes.is_empty()
        && bytes.len() <= 255
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_');
    if valid {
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
fn type_key(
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

pub(super) fn resolved(table: &TypeTable, ty: TypeId) -> TypeId {
    table.unwrap_named(ty)
}

fn reaches_handle(table: &TypeTable, ty: TypeId, visited: &mut BTreeSet<TypeId>) -> bool {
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
        Some(TypeKind::Pointer { target, .. }) => reaches_handle(table, *target, visited),
        Some(TypeKind::Array { elem, .. }) => reaches_handle(table, *elem, visited),
        Some(TypeKind::Struct { fields, .. }) => fields
            .iter()
            .any(|field| reaches_handle(table, field.ty, visited)),
        Some(TypeKind::Union { fields, .. }) => fields
            .iter()
            .any(|field| reaches_handle(table, field.ty, visited)),
        Some(TypeKind::Named { underlying, .. }) => reaches_handle(table, *underlying, visited),
        Some(TypeKind::TaggedEnum { variants, .. }) => variants.iter().any(|variant| {
            variant
                .payload
                .iter()
                .any(|&payload| reaches_handle(table, payload, visited))
        }),
        _ => false,
    }
}

//! Deterministic `utiny_abi.h` generation (`SPEC-ABI-001` section 4.6,
//! ABI-LAYOUT-08).
//!
//! The header is a pure function of the verified module's public exports:
//! prototypes are sorted by symbol and function-pointer typedefs by a canonical
//! signature key, so the same module always produces the same bytes. The header
//! only spells types with a settled C representation; anything else becomes an
//! `E-ABI-*` diagnostic instead of a silently wrong prototype.

use std::fmt::Write as _;
use utiny_abi::ABI_ID;
use utiny_abi::ABI_VERSION;
use utiny_base::source::digest_bytes;
use utiny_ir::v2::ExportFunc;

use std::collections::{BTreeMap, BTreeSet};

use utiny_abi::is_valid_c_symbol;
use utiny_base::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_ir::v2::{FloatWidth, TypeId, TypeKind, TypeTable, VerifiedModuleIrV2};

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
    let parts = collect_module(module)?;
    Ok(render_header(&parts.typedefs, &parts.prototypes))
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

// --- modules ---
/// Canonical header parts of one verified module.
///
/// Typedefs are keyed by their canonical name (a signature hash), prototypes by
/// export symbol; both maps therefore merge across modules without reordering.
struct HeaderParts {
    typedefs: BTreeMap<String, String>,
    prototypes: BTreeMap<String, String>,
}

/// Validates every public export of one module and renders its header parts.
fn collect_module(module: &VerifiedModuleIrV2) -> DiagnosticResult<HeaderParts> {
    let m = module.module();
    let table = &m.local_type_table;
    let mut public: Vec<&ExportFunc> = m
        .exports
        .iter()
        .filter(|e| e.is_public && !e.is_hidden)
        .collect();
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
    let fn_names: BTreeMap<TypeId, String> = fn_types
        .iter()
        .map(|(key, &ty)| (ty, fn_name(key)))
        .collect();
    let mut typedefs = BTreeMap::new();
    for (&ty, name) in &fn_names {
        typedefs.insert(name.clone(), typedef_line(table, &fn_names, ty)?);
    }
    let mut prototypes = BTreeMap::new();
    for export in &public {
        prototypes.insert(
            export.symbol.clone(),
            prototype_line(table, &fn_names, export)?,
        );
    }
    Ok(HeaderParts {
        typedefs,
        prototypes,
    })
}

/// Merges every verified module's public exports into one deterministic header.
///
/// The per-module type tables never meet: typedef identity is the signature
/// hash, and prototypes are ordered by symbol. A symbol exported more than once
/// is rejected up front by the ABI-SYM-06 collision check.
pub fn emit_abi_header_for_modules(modules: &[VerifiedModuleIrV2]) -> DiagnosticResult<String> {
    crate::abi_symbol_collision::ensure_unique_public_exports(modules)?;
    let mut typedefs: BTreeMap<String, String> = BTreeMap::new();
    let mut prototypes: BTreeMap<String, String> = BTreeMap::new();
    for module in modules {
        let parts = collect_module(module)?;
        typedefs.extend(parts.typedefs);
        for (symbol, line) in parts.prototypes {
            prototypes.insert(symbol, line);
        }
    }
    Ok(render_header(&typedefs, &prototypes))
}

// --- render ---
const HEADER_GUARD: &str = "UTINY_ABI_H";

/// Renders the shared header skeleton around already-collected canonical parts.
///
/// Both maps are ordered by their key (typedef name / export symbol), so the
/// output is independent of module order and export order.
fn render_header(
    typedefs: &BTreeMap<String, String>,
    prototypes: &BTreeMap<String, String>,
) -> String {
    let mut out = String::new();
    out.push_str("/*\n");
    let _ = writeln!(
        out,
        " * {ABI_HEADER_NAME} — generated from a verified utiny module by {ABI_ID} ({ABI_VERSION})."
    );
    out.push_str(
        " * Deterministic output (SPEC-ABI-001 ABI-LAYOUT-08); do not edit by hand.\n */\n",
    );
    let _ = write!(out, "#ifndef {HEADER_GUARD}\n#define {HEADER_GUARD}\n\n");
    out.push_str("#include <stdbool.h>\n#include <stdint.h>\n\n");
    out.push_str("#ifdef __cplusplus\nextern \"C\" {\n#endif\n\n");
    out.push_str("typedef struct utiny_string { const char *ptr; uint64_t len; } utiny_string;\n");
    out.push_str(
        "typedef struct utiny_slice { void *ptr; uint64_t len; uint64_t cap; } utiny_slice;\n\n",
    );
    for line in typedefs.values() {
        let _ = writeln!(out, "{line}");
    }
    if !typedefs.is_empty() {
        out.push('\n');
    }
    for line in prototypes.values() {
        let _ = writeln!(out, "{line}");
    }
    out.push('\n');
    out.push_str("#ifdef __cplusplus\n}\n#endif\n\n");
    let _ = writeln!(out, "#endif /* {HEADER_GUARD} */");
    out
}

fn fn_name(key: &str) -> String {
    let digest = digest_bytes(key.as_bytes());
    let hex = digest.strip_prefix("sha256:").unwrap_or(&digest);
    format!("utiny_fn_{}", &hex[..16])
}

/// One typedef line for a function-pointer type, named by its signature hash.
fn typedef_line(
    table: &TypeTable,
    fn_names: &BTreeMap<TypeId, String>,
    ty: TypeId,
) -> DiagnosticResult<String> {
    let name = fn_names.get(&ty).ok_or_else(|| {
        abi_error(
            "E-ABI-TYPE-UNSUPPORTED",
            "function pointer type was not collected for the header",
            "report this as a compiler bug",
        )
    })?;
    let (ret, args) = fn_typedef(table, fn_names, ty)?;
    Ok(format!("typedef {ret} (*{name})({args});"))
}

/// One prototype line for a public export.
fn prototype_line(
    table: &TypeTable,
    fn_names: &BTreeMap<TypeId, String>,
    export: &ExportFunc,
) -> DiagnosticResult<String> {
    let ret = match export.results.as_slice() {
        [] => "void".to_owned(),
        [result] if resolved(table, *result) == table.unit_id() => "void".to_owned(),
        [result] => spell(table, fn_names, *result)?,
        _ => unreachable!("multi-result exports are rejected before rendering"),
    };
    let mut params = Vec::with_capacity(export.params.len());
    for (index, &param) in export.params.iter().enumerate() {
        params.push(format!("{} arg{index}", spell(table, fn_names, param)?));
    }
    let params = if params.is_empty() {
        "void".to_owned()
    } else {
        params.join(", ")
    };
    Ok(format!("{ret} {}({params});", export.symbol))
}

fn fn_typedef(
    table: &TypeTable,
    fn_names: &BTreeMap<TypeId, String>,
    ty: TypeId,
) -> DiagnosticResult<(String, String)> {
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
    let ret = match results.as_slice() {
        [] => "void".to_owned(),
        [result] => spell(table, fn_names, *result)?,
        _ => unreachable!("multi-result function types are rejected before rendering"),
    };
    let mut spelled = Vec::with_capacity(params.len());
    for &param in params {
        spelled.push(spell(table, fn_names, param)?);
    }
    let args = if spelled.is_empty() {
        "void".to_owned()
    } else {
        spelled.join(", ")
    };
    Ok((ret, args))
}

fn spell(
    table: &TypeTable,
    fn_names: &BTreeMap<TypeId, String>,
    ty: TypeId,
) -> DiagnosticResult<String> {
    let ty = resolved(table, ty);
    let Some(kind) = table.get(ty) else {
        return Err(abi_error(
            "E-ABI-TYPE-UNSUPPORTED",
            "type id out of bounds",
            "",
        ));
    };
    Ok(match kind {
        TypeKind::Unit => "void".to_owned(),
        TypeKind::Bool => "bool".to_owned(),
        TypeKind::Int { width, signed } => {
            let bits = width.bits();
            format!("{}int{bits}_t", if *signed { "" } else { "u" })
        }
        TypeKind::Float { width } => match width {
            FloatWidth::F32 => "float".to_owned(),
            FloatWidth::F64 => "double".to_owned(),
        },
        TypeKind::Complex { elem } => match elem {
            FloatWidth::F32 => "float _Complex".to_owned(),
            FloatWidth::F64 => "double _Complex".to_owned(),
        },
        TypeKind::String => "utiny_string".to_owned(),
        TypeKind::Pointer { .. } => "void *".to_owned(),
        TypeKind::Func { .. } => {
            let name = fn_names.get(&ty).ok_or_else(|| {
                abi_error(
                    "E-ABI-TYPE-UNSUPPORTED",
                    "function pointer type was not collected for the header",
                    "report this as a compiler bug",
                )
            })?;
            name.clone()
        }
        TypeKind::Slice { .. } => {
            return Err(abi_error(
                "E-ABI-TYPE-UNSUPPORTED",
                "a slice has no by-value utiny.abi.v1 C representation (SLICE-02)",
                "pass a pointer to the slice",
            ));
        }
        _ => {
            return Err(abi_error(
                "E-ABI-TYPE-UNSUPPORTED",
                "type has no utiny.abi.v1 C representation",
                "",
            ));
        }
    })
}

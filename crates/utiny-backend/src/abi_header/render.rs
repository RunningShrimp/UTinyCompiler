use std::collections::BTreeMap;
use std::fmt::Write as _;

use utiny_core::abi::{ABI_ID, ABI_VERSION};
use utiny_core::diagnostic::DiagnosticResult;
use utiny_core::source::digest_bytes;
use utiny_ir::v2::{ExportFunc, FloatWidth, TypeId, TypeKind, TypeTable};

use super::{ABI_HEADER_NAME, abi_error, resolved};

const HEADER_GUARD: &str = "UTINY_ABI_H";

/// Renders the shared header skeleton around already-collected canonical parts.
///
/// Both maps are ordered by their key (typedef name / export symbol), so the
/// output is independent of module order and export order.
pub(super) fn render_header(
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

pub(super) fn fn_name(key: &str) -> String {
    let digest = digest_bytes(key.as_bytes());
    let hex = digest.strip_prefix("sha256:").unwrap_or(&digest);
    format!("utiny_fn_{}", &hex[..16])
}

/// One typedef line for a function-pointer type, named by its signature hash.
pub(super) fn typedef_line(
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
pub(super) fn prototype_line(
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

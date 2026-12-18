//! C declarator/type-text rendering for the module-level global definitions
//! (N-01b, AC-NATIVE-12). N-03 (2026-12-18): function-pointer declarators,
//! unions, deterministic tags for anonymous aggregates and const/volatile
//! qualification of the declarator side; the definition-line and initializer
//! half lives in `const_text_fn`.

use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::types::{FloatWidth, IntWidth, TypeId, TypeKind, TypeTable};

use super::dynamic_init;

pub fn c_pointee(table: &TypeTable, ptr_ty: TypeId) -> DiagnosticResult<(String, String)> {
    let resolved = table.unwrap_named(ptr_ty);
    match table.get(resolved) {
        Some(TypeKind::Pointer { target, .. }) => c_type_target(table, *target),
        _ => Err(dynamic_init(
            "a cell whose GlobalCell type is not a pointer",
        )),
    }
}

/// N-03: whether `ptr_ty` points at a function — such `GlobalCell`s are
/// function-address references, not data objects: the emitters must not
/// define them or declare them `extern`.
pub fn is_function_pointee(table: &TypeTable, ptr_ty: TypeId) -> bool {
    let resolved = table.unwrap_named(ptr_ty);
    if let Some(TypeKind::Pointer { target, .. }) = table.get(resolved) {
        let t = table.unwrap_named(*target);
        return matches!(table.get(t), Some(TypeKind::Func { .. }));
    }
    false
}

/// The tag of the struct/union/enum definition `ty` renders against: the
/// nominal name, or a deterministic generated tag for anonymous aggregates.
pub(super) fn tag_name(table: &TypeTable, ty: TypeId) -> DiagnosticResult<String> {
    let resolved = table.unwrap_named(ty);
    let Some(kind) = table.get(resolved) else {
        return Err(dynamic_init("an out-of-bounds type id"));
    };
    let name = match kind {
        TypeKind::Struct { nominal_id, .. }
        | TypeKind::Union { nominal_id, .. }
        | TypeKind::Enum { nominal_id, .. }
        | TypeKind::Named { nominal_id, .. } => &nominal_id.name,
        _ => {
            return Err(dynamic_init("a tag name over a non-nominal type"));
        }
    };
    let mut sanitized: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() {
        let digest: String = nominal_digest(kind)
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(12)
            .collect();
        sanitized = format!("utiny_ty_{digest}");
    }
    Ok(sanitized)
}

fn nominal_digest(kind: &TypeKind) -> String {
    match kind {
        TypeKind::Struct { nominal_id, .. }
        | TypeKind::Union { nominal_id, .. }
        | TypeKind::Enum { nominal_id, .. }
        | TypeKind::Named { nominal_id, .. } => nominal_id.def_digest.clone(),
        _ => String::new(),
    }
}

/// The C keyword + tag for a nominal type: `struct Outer`, `union U`,
/// `enum Color`; typedefs unwrap to their underlying nominal.
pub(super) fn tag_base(table: &TypeTable, ty: TypeId) -> DiagnosticResult<String> {
    let resolved = table.unwrap_named(ty);
    match table.get(resolved) {
        Some(TypeKind::Struct { .. }) => Ok(format!("struct {}", tag_name(table, ty)?)),
        Some(TypeKind::Union { .. }) => Ok(format!("union {}", tag_name(table, ty)?)),
        Some(TypeKind::Enum { .. }) => Ok(format!("enum {}", tag_name(table, ty)?)),
        Some(TypeKind::Named { underlying, .. }) => tag_base(table, *underlying),
        _ => Err(dynamic_init("a tag base over a non-nominal type")),
    }
}

/// The full C declarator of `ty` named `name`:
/// `int32_t arr[4]`, `int32_t (*op)(int32_t)`, `struct Outer o`.
pub(super) fn c_decl(table: &TypeTable, ty: TypeId, name: &str) -> DiagnosticResult<String> {
    let resolved = table.unwrap_named(ty);
    let Some(kind) = table.get(resolved) else {
        return Err(dynamic_init("an out-of-bounds type id"));
    };
    match kind {
        TypeKind::Int { width, signed } => Ok(trim_name(&int_c_name(*width, *signed), name)),
        TypeKind::Bool => Ok(trim_name("bool", name)),
        TypeKind::Float { width } => Ok(trim_name(
            match width {
                FloatWidth::F32 => "float",
                FloatWidth::F64 => "double",
            },
            name,
        )),
        TypeKind::Struct { .. } | TypeKind::Union { .. } | TypeKind::Enum { .. } => {
            Ok(format!("{} {name}", tag_base(table, ty)?))
        }
        TypeKind::Named { underlying, .. } => c_decl(table, *underlying, name),
        TypeKind::Array { elem, len } => c_decl(table, *elem, &format!("{name}[{len}]")),
        TypeKind::Pointer {
            target, qualifiers, ..
        } => {
            let t_resolved = table.unwrap_named(*target);
            match table.get(t_resolved) {
                Some(TypeKind::Func {
                    params, results, ..
                }) => {
                    let q = if qualifiers.is_const { "const " } else { "" };
                    fn_ptr_decl(table, params, results, &format!("{q}{name}"))
                }
                Some(TypeKind::Array { .. }) => {
                    let inner = if name.is_empty() {
                        "(*)".to_owned()
                    } else {
                        format!("(*{name})")
                    };
                    c_decl(table, *target, &inner)
                }
                _ => c_decl(table, *target, &format!("*{name}")),
            }
        }
        TypeKind::Func {
            params, results, ..
        } => {
            // A function-typed OBJECT: the frontend materializes a function
            // pointer global (`int (*op)(int,int) = add2;`) as a GlobalCell
            // whose content type is the function itself. The C object is
            // the pointer, so the declarator is the function-pointer form.
            fn_ptr_decl(table, params, results, name)
        }
        other => Err(dynamic_init(format!(
            "a file-scope global of an unsupported type ({:?})",
            std::mem::discriminant(other)
        ))),
    }
}

/// The declarator for a data object with cell-level qualifiers placed
/// correctly: `const`/`volatile` qualify the OBJECT, so a function-pointer
/// object must read `int32_t (*const cop)(...)` — a text prefix would bind
/// them to the return type (`const int32_t (*cop)(...)`, a different type).
/// Non-function objects keep the prefixed form.
pub fn c_decl_qualified(
    table: &TypeTable,
    ty: TypeId,
    name: &str,
    is_const: bool,
    is_volatile: bool,
) -> DiagnosticResult<String> {
    if !is_const && !is_volatile {
        return c_decl(table, ty, name);
    }
    let resolved = table.unwrap_named(ty);
    let (mut add_const, mut add_volatile) = (is_const, is_volatile);
    let fn_object = match table.get(resolved) {
        Some(TypeKind::Func { .. }) => true,
        Some(TypeKind::Pointer {
            target, qualifiers, ..
        }) => {
            // Qualifiers the pointer type already carries are placed inside
            // the declarator by `c_decl`; only add what is missing.
            add_const &= !qualifiers.is_const;
            add_volatile &= !qualifiers.is_volatile;
            let t = table.unwrap_named(*target);
            matches!(table.get(t), Some(TypeKind::Func { .. }))
        }
        _ => false,
    };
    if !fn_object {
        let mut prefix = String::new();
        if add_const {
            prefix.push_str("const ");
        }
        if add_volatile {
            prefix.push_str("volatile ");
        }
        return Ok(format!("{prefix}{}", c_decl(table, ty, name)?));
    }
    let mut inner = String::new();
    if add_const {
        inner.push_str("const ");
    }
    if add_volatile {
        inner.push_str("volatile ");
    }
    inner.push_str(name);
    match table.get(resolved) {
        Some(TypeKind::Func {
            params, results, ..
        }) => fn_ptr_decl(table, params, results, &inner),
        Some(TypeKind::Pointer { target, .. }) => {
            let t = table.unwrap_named(*target);
            match table.get(t) {
                Some(TypeKind::Func {
                    params, results, ..
                }) => fn_ptr_decl(table, params, results, &inner),
                _ => c_decl(table, ty, &inner),
            }
        }
        _ => c_decl(table, ty, &inner),
    }
}

/// The function-pointer declarator `ret (*inner)(params)`: shared by the
/// pointer-to-function arm (the declared type is the pointer) and the
/// function-typed object arm (the declared type is the function itself).
fn fn_ptr_decl(
    table: &TypeTable,
    params: &[TypeId],
    results: &[TypeId],
    inner: &str,
) -> DiagnosticResult<String> {
    let ret = match results.first() {
        Some(r) => c_decl(table, *r, "")?,
        None => "void".to_owned(),
    };
    let p_list = if params.is_empty() {
        "void".to_owned()
    } else {
        let rendered = params
            .iter()
            .map(|p| c_decl(table, *p, ""))
            .collect::<DiagnosticResult<Vec<_>>>()?;
        rendered.join(", ")
    };
    Ok(format!("{ret} (*{inner})({p_list})"))
}

fn trim_name(base: &str, name: &str) -> String {
    if name.is_empty() {
        base.to_owned()
    } else {
        format!("{base} {name}")
    }
}

pub(super) fn c_type_target(table: &TypeTable, ty: TypeId) -> DiagnosticResult<(String, String)> {
    let resolved = table.unwrap_named(ty);
    let Some(kind) = table.get(resolved) else {
        return Err(dynamic_init("an out-of-bounds type id"));
    };
    match kind {
        TypeKind::Int { width, signed } => {
            Ok((int_c_name(*width, *signed).to_owned(), String::new()))
        }
        TypeKind::Bool => Ok(("bool".to_owned(), String::new())),
        TypeKind::Float { width } => Ok((
            match width {
                FloatWidth::F32 => "float",
                FloatWidth::F64 => "double",
            }
            .to_owned(),
            String::new(),
        )),
        TypeKind::Pointer { target, .. } => {
            let (base, suffix) = c_type_target(table, *target)?;
            Ok((format!("{base} *"), suffix))
        }
        TypeKind::Array { elem, len } => {
            let (base, mut suffix) = c_type_target(table, *elem)?;
            suffix.push_str(&format!("[{len}]"));
            Ok((base, suffix))
        }
        TypeKind::Struct { .. } | TypeKind::Union { .. } | TypeKind::Enum { .. } => {
            Ok((tag_base(table, ty)?, String::new()))
        }
        TypeKind::Named { underlying, .. } => c_type_target(table, *underlying),
        other => Err(dynamic_init(format!(
            "a file-scope global of an unsupported type ({:?})",
            std::mem::discriminant(other)
        ))),
    }
}

fn int_c_name(width: IntWidth, signed: bool) -> &'static str {
    match (width, signed) {
        (IntWidth::I8, true) => "int8_t",
        (IntWidth::I16, true) => "int16_t",
        (IntWidth::I32, true) => "int32_t",
        (IntWidth::I64, true) => "int64_t",
        (IntWidth::I8, false) => "uint8_t",
        (IntWidth::I16, false) => "uint16_t",
        (IntWidth::I32, false) => "uint32_t",
        (IntWidth::I64, false) => "uint64_t",
    }
}

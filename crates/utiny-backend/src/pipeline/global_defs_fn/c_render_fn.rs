//! C text rendering of the module-level global definitions (N-01b,
//! AC-NATIVE-12): storage class, declarator and constant initializer.

use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::types::{FloatWidth, IntWidth, TypeId, TypeKind, TypeTable};

use super::dynamic_init;
use super::global_const::{GlobalConst, GlobalDefIR};

/// The C definition text of one module-level object, storage class included:
/// `int32_t arr[4] = {1, 2, 3, 0};` / `static int32_t hidden;` /
/// `int32_t *alias = &arr[1];`.
pub fn render_c_def(table: &TypeTable, def: &GlobalDefIR) -> DiagnosticResult<String> {
    let storage = if def.is_public { "" } else { "static " };
    let (base, suffix) = c_type_target(table, def.content_ty)?;
    let init = match &def.init {
        None => String::new(),
        Some(k) => format!(" = {}", c_const(table, k)),
    };
    Ok(format!("{storage}{base} {}{suffix}{init};", def.name))
}

#[allow(dead_code)]
pub(super) fn c_pointee(table: &TypeTable, ptr_ty: TypeId) -> DiagnosticResult<(String, String)> {
    let resolved = table.unwrap_named(ptr_ty);
    match table.get(resolved) {
        Some(TypeKind::Pointer { target, .. }) => c_type_target(table, *target),
        _ => Err(dynamic_init(
            "a cell whose GlobalCell type is not a pointer",
        )),
    }
}

/// `(base, suffix)` of the C declarator for one cell-content type: an array
/// contributes `[len]`, a pointer contributes `*`, so `int32_t *p` and
/// `int32_t arr[4]` both come out of the same walk.
fn c_type_target(table: &TypeTable, ty: TypeId) -> DiagnosticResult<(String, String)> {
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
        TypeKind::Struct { nominal_id, .. } | TypeKind::Named { nominal_id, .. } => {
            Ok((format!("struct {}", nominal_id.name), String::new()))
        }
        TypeKind::Enum { nominal_id, .. } => {
            Ok((format!("enum {}", nominal_id.name), String::new()))
        }
        _ => Err(dynamic_init(format!(
            "a file-scope global of an unsupported type ({:?})",
            std::mem::discriminant(kind)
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

fn c_const(table: &TypeTable, k: &GlobalConst) -> String {
    match k {
        GlobalConst::Scalar { ty, bits } => {
            let resolved = table.unwrap_named(*ty);
            match table.get(resolved) {
                Some(TypeKind::Float { .. }) => format!("{:e}", float_value(table, *ty, *bits)),
                Some(TypeKind::Bool) => format!("{bits}"),
                Some(TypeKind::Int { width, signed }) => {
                    let text = match width {
                        IntWidth::I64 if !*signed && *bits == u64::MAX => {
                            "18446744073709551615".to_owned()
                        }
                        IntWidth::I64 if *signed => format!("{} as i64", *bits as i64 as i128),
                        _ => format!("{bits}"),
                    };
                    if *signed && *width == IntWidth::I64 {
                        format!("({text})")
                    } else {
                        text
                    }
                }
                _ => format!("{bits}"),
            }
        }
        GlobalConst::Float { ty, bits } => format!("{:e}", float_value(table, *ty, *bits)),
        GlobalConst::Null => "0".to_owned(),
        GlobalConst::Str(b) => {
            let mut out = String::from("\"");
            for &byte in b {
                match byte {
                    b'"' => out.push_str("\\\""),
                    b'\\' => out.push_str("\\\\"),
                    b'\n' => out.push_str("\\n"),
                    b'\t' => out.push_str("\\t"),
                    0x20..=0x7e => out.push(byte as char),
                    other => out.push_str(&format!("\\{:03o}", other)),
                }
            }
            out.push('"');
            out
        }
        GlobalConst::Agg(items) => {
            let inner = items
                .iter()
                .map(|item| c_const(table, item))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{{ {inner} }}")
        }
        GlobalConst::PtrCell { base, elem_offset } => format!("&{base}[{elem_offset}]"),
    }
}

pub fn float_value(table: &TypeTable, ty: TypeId, bits: u64) -> f64 {
    let resolved = table.unwrap_named(ty);
    match table.get(resolved) {
        Some(TypeKind::Float { width }) => match width {
            FloatWidth::F32 => f32::from_bits(bits as u32) as f64,
            FloatWidth::F64 => f64::from_bits(bits),
        },
        _ => f64::from_bits(bits),
    }
}

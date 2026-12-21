//! C text rendering of the module-level definition lines (N-01b,
//! AC-NATIVE-12): storage class, declarator and constant initializer.
//! N-03 split (2026-12-18): `c_render_fn` keeps the declarator/type-text
//! half, this file the definition-line/initializer half — both under the
//! 300-line layout ratchet.

use std::collections::BTreeMap;

use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::types::{FloatWidth, IntWidth, TypeId, TypeKind, TypeTable};

use super::c_render_fn::c_decl_qualified;
use super::global_const::{GlobalConst, GlobalDefIR};
use crate::spi::native_codegen_error;

/// N-03 render context: the content types of the emitted objects (decides
/// `&cell` vs `&cell[off]`) and the emitted C name of every module function
/// (positional for module-internal helpers).
pub(super) struct RenderCtx<'a> {
    pub(super) cell_tys: &'a BTreeMap<String, TypeId>,
    pub(super) fn_names: &'a BTreeMap<String, String>,
}

/// The C definition text of one module-level object, storage class included:
/// `int32_t arr[4] = {1, 2, 3, 0};` / `static int32_t hidden;` /
/// `int32_t *alias = &arr[1];` (compat entry, legacy `&cell[off]` forms).
pub fn render_c_def(table: &TypeTable, def: &GlobalDefIR) -> DiagnosticResult<String> {
    let cells = BTreeMap::new();
    let fns = BTreeMap::new();
    render_c_def_ctx(
        table,
        def,
        &RenderCtx {
            cell_tys: &cells,
            fn_names: &fns,
        },
    )
}

pub(super) fn render_c_def_ctx(
    table: &TypeTable,
    def: &GlobalDefIR,
    ctx: &RenderCtx,
) -> DiagnosticResult<String> {
    // N-03c (2026-12-18): clang drops unreferenced static definitions even at
    // -O0 (nm proves it for `static const int x = 1;` and non-const alike),
    // and the const cells' bodies read private prologue copies, so nothing in
    // the text references them by name. The entry-less object is the module's
    // data ABI surface — every non-public definition must be retained, so the
    // renderer pins it with `used` (emission intent, not a semantic change:
    // check / VM / LIR are untouched). Public definitions have external
    // linkage and are always emitted; they need no attribute.
    let storage = if def.is_public {
        ""
    } else {
        "static __attribute__((used)) "
    };
    let init = match &def.init {
        None => String::new(),
        Some(k) => format!(" = {}", c_const(table, k, ctx)?),
    };
    // N-03c: `const`/`volatile` qualify the object, so a function-pointer
    // object must carry them inside the declarator (`ret (*const name)(...)`);
    // other objects keep the prefixed form.
    let decl = c_decl_qualified(
        table,
        def.content_ty,
        &def.name,
        def.is_const,
        def.is_volatile,
    )?;
    Ok(format!("{storage}{decl}{init};"))
}

fn c_const(table: &TypeTable, k: &GlobalConst, ctx: &RenderCtx) -> DiagnosticResult<String> {
    match k {
        GlobalConst::Scalar { ty, bits } => {
            let resolved = table.unwrap_named(*ty);
            Ok(match table.get(resolved) {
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
            })
        }
        GlobalConst::Float { ty, bits } => Ok(format!("{:e}", float_value(table, *ty, *bits))),
        GlobalConst::Null => Ok("0".to_owned()),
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
            Ok(out)
        }
        GlobalConst::Agg(items) => {
            let inner = items
                .iter()
                .map(|item| c_const(table, item, ctx))
                .collect::<DiagnosticResult<Vec<_>>>()?
                .join(", ");
            Ok(format!("{{ {inner} }}"))
        }
        GlobalConst::UnionInit { field, value } => {
            Ok(format!("{{ .{field} = {} }}", c_const(table, value, ctx)?))
        }
        GlobalConst::FlexAgg { field, fixed, tail } => {
            let tail_text = match tail.as_ref() {
                GlobalConst::Null => "{ 0 }".to_owned(),
                other => c_const(table, other, ctx)?,
            };
            let mut parts = fixed
                .iter()
                .map(|item| c_const(table, item, ctx))
                .collect::<DiagnosticResult<Vec<_>>>()?;
            parts.push(format!(".{field} = {tail_text}"));
            Ok(format!("{{ {} }}", parts.join(", ")))
        }
        GlobalConst::PtrCell { base, elem_offset } => {
            if let Some(&base_ty) = ctx.cell_tys.get(base) {
                let resolved = table.unwrap_named(base_ty);
                if let Some(TypeKind::Struct { flex_member, .. }) = table.get(resolved) {
                    if let Some(flex) = flex_member
                        && *elem_offset == flex.byte_offset as i64
                    {
                        return Ok(format!("&{base}.{}[0]", flex.name));
                    }
                    if *elem_offset != 0 {
                        let detail = flex_member
                            .as_ref()
                            .map(|flex| {
                                format!(
                                    "its flexible array member `{}` is at byte offset {}",
                                    flex.name, flex.byte_offset
                                )
                            })
                            .unwrap_or_else(|| "it has no flexible array member".to_owned());
                        return Err(native_codegen_error(
                            "E-NATIVE-UNSUPPORTED-INST",
                            format!(
                                "a pointer into struct cell `{base}` at byte offset {elem_offset} cannot be rendered as a C static initializer: {detail}"
                            ),
                            "take the flexible array member address at its declared offset (the struct member form), not a scaled struct index",
                        ));
                    }
                }
            }
            // A scalar base cannot be indexed (`&g`, never `&g[0]`); an array
            // base keeps the element form, which also fixes the pointer type.
            let is_array = matches!(
                ctx.cell_tys
                    .get(base)
                    .copied()
                    .map(|t| table.get(table.unwrap_named(t)).cloned()),
                Some(Some(TypeKind::Array { .. }))
            );
            if is_array || *elem_offset != 0 {
                Ok(format!("&{base}[{elem_offset}]"))
            } else {
                Ok(format!("&{base}"))
            }
        }
        GlobalConst::FnAddr { name } => {
            let cname = ctx.fn_names.get(name).unwrap_or(name).clone();
            Ok(format!("&{cname}"))
        }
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

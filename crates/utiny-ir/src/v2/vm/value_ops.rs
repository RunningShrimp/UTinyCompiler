use super::*;

impl VmValue {
    pub fn matches_type_in(&self, table: &TypeTable, ty: TypeId) -> bool {
        let resolved = table.unwrap_named(ty);
        let Some(kind) = table.get(resolved) else {
            return false;
        };
        match (self, kind) {
            (Self::Bool { .. }, TypeKind::Bool) => true,
            (
                Self::Int { width, signed, .. },
                TypeKind::Int {
                    width: w2,
                    signed: s2,
                },
            ) => width == w2 && signed == s2,
            (
                Self::Float32 { .. },
                TypeKind::Float {
                    width: FloatWidth::F32,
                },
            ) => true,
            (
                Self::Float64 { .. },
                TypeKind::Float {
                    width: FloatWidth::F64,
                },
            ) => true,
            (
                Self::Complex64 { .. },
                TypeKind::Complex {
                    elem: FloatWidth::F32,
                },
            ) => true,
            (
                Self::Complex128 { .. },
                TypeKind::Complex {
                    elem: FloatWidth::F64,
                },
            ) => true,
            (Self::String { .. }, TypeKind::String) => true,
            (Self::Pointer { .. }, TypeKind::Pointer { .. }) => true,
            (
                Self::FuncPtr { .. },
                TypeKind::Func {
                    is_closure: false, ..
                },
            ) => true,
            (
                Self::Closure { .. },
                TypeKind::Func {
                    is_closure: true, ..
                },
            ) => true,
            (Self::Map { ty: mty, .. }, TypeKind::Map { .. }) => *mty == resolved,
            (Self::Interface { .. }, TypeKind::Interface { .. }) => true,
            (Self::Chan { elem_ty, .. }, TypeKind::Chan { elem, .. }) => elem_ty == elem,
            (Self::Slice { elem_ty, .. }, TypeKind::Slice { elem }) => elem_ty == elem,
            (Self::Array { elems, .. }, TypeKind::Array { elem, len }) => {
                elems.len() as u64 == *len && elems.iter().all(|v| v.matches_type_in(table, *elem))
            }
            (Self::Struct { ty: sty, fields }, TypeKind::Struct { fields: defs, .. }) => {
                *sty == resolved
                    && fields.len() == defs.len()
                    && fields
                        .iter()
                        .zip(defs)
                        .all(|(v, d)| v.matches_type_in(table, d.ty))
            }
            (Self::Union { ty: uty, .. }, TypeKind::Union { .. }) => *uty == resolved,
            (
                Self::TaggedEnum {
                    ty: ety,
                    variant_idx,
                    fields,
                    ..
                },
                TypeKind::TaggedEnum { variants, .. },
            ) => {
                *ety == resolved
                    && variants.get(*variant_idx).is_some_and(|v| {
                        fields.len() == v.payload.len()
                            && fields
                                .iter()
                                .zip(&v.payload)
                                .all(|(val, &pty)| val.matches_type_in(table, pty))
                    })
            }
            (Self::Dyn(_), TypeKind::DynValue) => true,
            (Self::Rc { elem_ty, .. }, TypeKind::Rc { elem }) => elem_ty == elem,
            (Self::RefCell { elem_ty, .. }, TypeKind::RefCell { elem }) => elem_ty == elem,
            _ => false,
        }
    }

    pub fn display_cli(&self) -> String {
        match self {
            Self::Bool { value } => value.to_string(),
            Self::Int {
                width,
                signed,
                bits,
            } => {
                if *signed {
                    sign_extend(*bits, width.bits()).to_string()
                } else {
                    truncate_bits(*bits, width.bits()).to_string()
                }
            }
            Self::Float32 { bits } => format!(
                "{} (f32 bits=0x{bits:08x} class={:?})",
                f32::from_bits(*bits),
                classify_f32(*bits)
            ),
            Self::Float64 { bits } => format!(
                "{} (f64 bits=0x{bits:016x} class={:?})",
                f64::from_bits(*bits),
                classify_f64(*bits)
            ),
            Self::Complex64 { re_bits, im_bits } => format!(
                "({}+{}i) (c64 re=0x{re_bits:08x} im=0x{im_bits:08x})",
                f32::from_bits(*re_bits),
                f32::from_bits(*im_bits)
            ),
            Self::Complex128 { re_bits, im_bits } => format!(
                "({}+{}i) (c128 re=0x{re_bits:016x} im=0x{im_bits:016x})",
                f64::from_bits(*re_bits),
                f64::from_bits(*im_bits)
            ),
            Self::String { bytes } => format!("{:?}", String::from_utf8_lossy(bytes)),
            Self::Pointer { handle } => {
                if handle.is_null() {
                    "null".to_owned()
                } else {
                    format!("ptr(alloc={}, off={})", handle.alloc_id, handle.offset)
                }
            }
            Self::FuncPtr { function } => match function {
                None => "null_func".to_owned(),
                Some(idx) => format!("func({idx})"),
            },
            Self::Closure { function, .. } => match function {
                None => "nil_closure".to_owned(),
                Some(idx) => format!("closure({idx})"),
            },
            Self::Map { map_id, .. } => match map_id {
                None => "nil_map".to_owned(),
                Some(id) => format!("map({id})"),
            },
            Self::Interface {
                concrete_ty,
                payload,
                ..
            } => match (concrete_ty, payload) {
                (Some(ct), Some(p)) => format!("iface(ty={}, {})", ct.0, p.display_cli()),
                _ => "nil_iface".to_owned(),
            },
            Self::Chan { chan_id, .. } => match chan_id {
                None => "nil_chan".to_owned(),
                Some(id) => format!("chan({id})"),
            },
            Self::Slice { len, cap, .. } => format!("slice(len={len}, cap={cap})"),
            Self::Array { elems, .. } => {
                let parts: Vec<String> = elems.iter().map(Self::display_cli).collect();
                format!("[{}]", parts.join(", "))
            }
            Self::Struct { fields, .. } => {
                let parts: Vec<String> = fields.iter().map(Self::display_cli).collect();
                format!("{{{}}}", parts.join(", "))
            }
            Self::Union { bytes, .. } => format!("union({} bytes)", bytes.len()),
            Self::TaggedEnum { tag, fields, .. } => {
                let parts: Vec<String> = fields.iter().map(Self::display_cli).collect();
                format!("enum#{tag}({})", parts.join(", "))
            }
            Self::Dyn(d) => format!("dyn({d:?})"),
            Self::Rc { rc_id, .. } => match rc_id {
                None => "null_rc".to_owned(),
                Some(id) => format!("rc({id})"),
            },
            Self::RefCell { cell_id, .. } => match cell_id {
                None => "null_refcell".to_owned(),
                Some(id) => format!("refcell({id})"),
            },
        }
    }

    pub fn to_json_value(&self) -> Value {
        match self {
            Self::Bool { value } => json!({"kind": "bool", "value": value}),
            Self::Int {
                width,
                signed,
                bits,
            } => {
                let kind = match (width, signed) {
                    (IntWidth::I8, true) => "i8",
                    (IntWidth::I8, false) => "u8",
                    (IntWidth::I16, true) => "i16",
                    (IntWidth::I16, false) => "u16",
                    (IntWidth::I32, true) => "i32",
                    (IntWidth::I32, false) => "u32",
                    (IntWidth::I64, true) => "i64",
                    (IntWidth::I64, false) => "u64",
                };
                if *signed {
                    json!({"kind": kind, "value": sign_extend(*bits, width.bits())})
                } else {
                    json!({"kind": kind, "value": truncate_bits(*bits, width.bits())})
                }
            }
            Self::Float32 { bits } => json!({
                "kind": "f32", "bits": bits, "class": classify_f32(*bits),
            }),
            Self::Float64 { bits } => json!({
                "kind": "f64", "bits": bits, "class": classify_f64(*bits),
            }),
            Self::Complex64 { re_bits, im_bits } => json!({
                "kind": "complex64", "re_bits": re_bits, "im_bits": im_bits,
                "re_class": classify_f32(*re_bits), "im_class": classify_f32(*im_bits),
            }),
            Self::Complex128 { re_bits, im_bits } => json!({
                "kind": "complex128", "re_bits": re_bits, "im_bits": im_bits,
                "re_class": classify_f64(*re_bits), "im_class": classify_f64(*im_bits),
            }),
            Self::String { bytes } => json!({
                "kind": "string", "value": String::from_utf8_lossy(bytes), "bytes": bytes,
            }),
            Self::Pointer { handle } => json!({
                "kind": "pointer", "alloc_id": handle.alloc_id, "offset": handle.offset,
            }),
            Self::FuncPtr { function } => json!({"kind": "func_ptr", "function": function}),
            Self::Closure { function, .. } => json!({"kind": "closure", "function": function}),
            Self::Map { map_id, .. } => json!({"kind": "map", "map_id": map_id}),
            Self::Interface {
                concrete_ty,
                payload,
                ..
            } => json!({
                "kind": "interface",
                "concrete_ty": concrete_ty.map(|t| t.0),
                "payload": payload.as_ref().map(|p| p.to_json_value()),
            }),
            Self::Chan { chan_id, .. } => json!({"kind": "chan", "chan_id": chan_id}),
            Self::Slice { len, cap, .. } => json!({"kind": "slice", "len": len, "cap": cap}),
            Self::Array { elems, .. } => json!({
                "kind": "array", "elems": elems.iter().map(Self::to_json_value).collect::<Vec<_>>(),
            }),
            Self::Struct { fields, .. } => json!({
                "kind": "struct", "fields": fields.iter().map(Self::to_json_value).collect::<Vec<_>>(),
            }),
            Self::Union { bytes, .. } => json!({"kind": "union", "bytes": bytes}),
            Self::TaggedEnum { tag, fields, .. } => json!({
                "kind": "tagged_enum",
                "tag": tag,
                "fields": fields.iter().map(Self::to_json_value).collect::<Vec<_>>(),
            }),
            Self::Dyn(d) => serde_json::to_value(d).unwrap_or(Value::Null),
            Self::Rc { rc_id, .. } => json!({"kind": "rc", "rc_id": rc_id}),
            Self::RefCell { cell_id, .. } => json!({"kind": "refcell", "cell_id": cell_id}),
        }
    }
}

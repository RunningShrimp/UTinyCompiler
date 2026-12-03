use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, RelatedSpan, SourceSpan};
use utiny_core::numerics::{
    IntFault, IntOverflowPolicy, NumericCmp, NumericComplexOp, NumericFloatOp, NumericIntOp,
    canonicalize_f32, canonicalize_f64, classify_f32, classify_f64, eval_complex64_eq,
    eval_complex64_op, eval_complex128_eq, eval_complex128_op, eval_f32_cmp, eval_f32_op,
    eval_f32_to_f64, eval_f64_cmp, eval_f64_op, eval_f64_to_f32, eval_float_to_int_c11,
    eval_float_to_int_go, eval_int_cast, eval_int_cmp, eval_int_op, eval_int_to_f32,
    eval_int_to_f64, sign_extend, truncate_bits,
};

use crate::vm::{DEFAULT_MAX_FRAMES, MAX_FRAME_BUDGET, MAX_STEP_BUDGET};

use super::dyn_runtime::{
    DynArena, DynVal, RcCell, RefCellState, box_vm_value, eval_dyn_const, unbox_dyn_value,
};
use super::inst::{
    CastMode, CompareOpV2, ComplexOp, DynContainerOp, FloatOp, InstructionV2, IntOp, OverflowMode,
    SelectCaseOp, StdlibBuiltinOp, TerminatorV2, VerifiedIrV2,
};
use super::memory::{
    AllocKind, MemoryStore, PtrHandle, decode_union_field, encode_union_field, load_value_from_mem,
    store_value_to_mem,
};
use super::types::{BitFieldSpec, FloatWidth, IntWidth, TypeId, TypeKind, TypeTable};

pub const DEFAULT_MAX_MEMORY_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_MEMORY_BUDGET: usize = 64 * 1024 * 1024;
pub const DEFAULT_MAX_GOROUTINES: usize = 256;
pub const MAX_GOROUTINE_BUDGET: usize = 4_096;
pub const DEFAULT_QUANTUM_STEPS: u64 = 64;
pub const MAX_QUANTUM_STEPS: u64 = 1_024;
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 1024 * 1024;
pub const MAX_OUTPUT_BUDGET: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct RunLimitsV2 {
    pub max_steps: u64,
    pub max_frames: usize,
    pub max_memory_bytes: usize,
    pub max_goroutines: usize,
    pub quantum_steps: u64,
    pub max_output_bytes: usize,
}

impl Default for RunLimitsV2 {
    fn default() -> Self {
        Self {
            max_steps: 1_000_000,
            max_frames: DEFAULT_MAX_FRAMES,
            max_memory_bytes: DEFAULT_MAX_MEMORY_BYTES,
            max_goroutines: DEFAULT_MAX_GOROUTINES,
            quantum_steps: DEFAULT_QUANTUM_STEPS,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmExecResult {
    pub values: Vec<VmValue>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VmValue {
    Bool {
        value: bool,
    },
    Int {
        width: IntWidth,
        signed: bool,
        bits: u64,
    },
    Float32 {
        bits: u32,
    },
    Float64 {
        bits: u64,
    },
    Complex64 {
        re_bits: u32,
        im_bits: u32,
    },
    Complex128 {
        re_bits: u64,
        im_bits: u64,
    },
    String {
        bytes: Vec<u8>,
    },
    Pointer {
        handle: PtrHandle,
    },
    FuncPtr {
        function: Option<usize>,
    },
    Closure {
        function: Option<usize>,
        env: Option<PtrHandle>,
    },
    Map {
        ty: TypeId,
        map_id: Option<u64>,
    },
    Interface {
        concrete_ty: Option<TypeId>,
        itable_idx: Option<usize>,
        payload: Option<Box<VmValue>>,
    },
    Chan {
        elem_ty: TypeId,
        chan_id: Option<u64>,
    },
    Slice {
        elem_ty: TypeId,
        data: PtrHandle,
        len: usize,
        cap: usize,
    },
    Array {
        elem_ty: TypeId,
        elems: Vec<VmValue>,
    },
    Struct {
        ty: TypeId,
        fields: Vec<VmValue>,
    },
    Union {
        ty: TypeId,
        bytes: Vec<u8>,
        provenance: Option<PtrHandle>,
    },
    TaggedEnum {
        ty: TypeId,
        tag: u32,
        variant_idx: usize,
        fields: Vec<VmValue>,
    },
    Dyn(DynVal),
    Rc {
        elem_ty: TypeId,
        rc_id: Option<u64>,
    },
    RefCell {
        elem_ty: TypeId,
        cell_id: Option<u64>,
    },
}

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

pub fn zero_value(table: &TypeTable, ty: TypeId) -> VmValue {
    match table.get(ty).expect("verified TypeId") {
        TypeKind::Bool => VmValue::Bool { value: false },
        TypeKind::Int { width, signed } => VmValue::Int {
            width: *width,
            signed: *signed,
            bits: 0,
        },
        TypeKind::Float {
            width: FloatWidth::F32,
        } => VmValue::Float32 { bits: 0 },
        TypeKind::Float {
            width: FloatWidth::F64,
        } => VmValue::Float64 { bits: 0 },
        TypeKind::Complex {
            elem: FloatWidth::F32,
        } => VmValue::Complex64 {
            re_bits: 0,
            im_bits: 0,
        },
        TypeKind::Complex {
            elem: FloatWidth::F64,
        } => VmValue::Complex128 {
            re_bits: 0,
            im_bits: 0,
        },
        TypeKind::String => VmValue::String { bytes: Vec::new() },
        TypeKind::Pointer { .. } => VmValue::Pointer {
            handle: PtrHandle::null(),
        },
        TypeKind::Func {
            is_closure: false, ..
        } => VmValue::FuncPtr { function: None },
        TypeKind::Func {
            is_closure: true, ..
        } => VmValue::Closure {
            function: None,
            env: None,
        },
        TypeKind::Map { .. } => VmValue::Map { ty, map_id: None },
        TypeKind::Interface { .. } => VmValue::Interface {
            concrete_ty: None,
            itable_idx: None,
            payload: None,
        },
        TypeKind::Chan { elem, .. } => VmValue::Chan {
            elem_ty: *elem,
            chan_id: None,
        },
        TypeKind::Slice { elem } => VmValue::Slice {
            elem_ty: *elem,
            data: PtrHandle::null(),
            len: 0,
            cap: 0,
        },
        TypeKind::Array { elem, len } => VmValue::Array {
            elem_ty: *elem,
            elems: vec![zero_value(table, *elem); *len as usize],
        },
        TypeKind::Struct { fields, .. } => VmValue::Struct {
            ty,
            fields: fields.iter().map(|f| zero_value(table, f.ty)).collect(),
        },
        TypeKind::Union { size, .. } => VmValue::Union {
            ty,
            bytes: vec![0; *size as usize],
            provenance: None,
        },
        TypeKind::Enum { underlying, .. } | TypeKind::Named { underlying, .. } => {
            zero_value(table, *underlying)
        }
        TypeKind::TaggedEnum { variants, .. } => {
            let v0 = &variants[0];
            VmValue::TaggedEnum {
                ty,
                tag: v0.tag,
                variant_idx: 0,
                fields: v0.payload.iter().map(|&p| zero_value(table, p)).collect(),
            }
        }
        TypeKind::DynValue => VmValue::Dyn(DynVal::Null),
        TypeKind::Rc { elem } => VmValue::Rc {
            elem_ty: *elem,
            rc_id: None,
        },
        TypeKind::RefCell { elem } => VmValue::RefCell {
            elem_ty: *elem,
            cell_id: None,
        },
        TypeKind::Unit => unreachable!("zero_value cannot construct unit"),
    }
}

fn normalize_bitfield(val: VmValue, bf: BitFieldSpec) -> VmValue {
    match val {
        VmValue::Bool { value } => VmValue::Bool { value },
        VmValue::Int {
            width,
            signed,
            bits,
        } => {
            let masked = if bf.bit_width >= 64 {
                bits
            } else {
                let mask = (1_u64 << bf.bit_width) - 1;
                let low = bits & mask;
                if bf.signed && (low & (1_u64 << (bf.bit_width - 1))) != 0 {
                    low | !mask
                } else {
                    low
                }
            };
            VmValue::Int {
                width,
                signed,
                bits: truncate_bits(masked, width.bits()),
            }
        }
        other => other,
    }
}

fn vm_values_equal(lhs: &VmValue, rhs: &VmValue) -> bool {
    match (lhs, rhs) {
        (VmValue::Bool { value: a }, VmValue::Bool { value: b }) => a == b,
        (
            VmValue::Int {
                width,
                signed,
                bits: a,
            },
            VmValue::Int { bits: b, .. },
        ) => eval_int_cmp(width.bits(), *signed, NumericCmp::Eq, *a, *b),
        (VmValue::Float32 { bits: a }, VmValue::Float32 { bits: b }) => {
            eval_f32_cmp(NumericCmp::Eq, *a, *b)
        }
        (VmValue::Float64 { bits: a }, VmValue::Float64 { bits: b }) => {
            eval_f64_cmp(NumericCmp::Eq, *a, *b)
        }
        (
            VmValue::Complex64 {
                re_bits: ar,
                im_bits: ai,
            },
            VmValue::Complex64 {
                re_bits: br,
                im_bits: bi,
            },
        ) => eval_complex64_eq((*ar, *ai), (*br, *bi)),
        (
            VmValue::Complex128 {
                re_bits: ar,
                im_bits: ai,
            },
            VmValue::Complex128 {
                re_bits: br,
                im_bits: bi,
            },
        ) => eval_complex128_eq((*ar, *ai), (*br, *bi)),
        (VmValue::String { bytes: a }, VmValue::String { bytes: b }) => a == b,
        (VmValue::Pointer { handle: a }, VmValue::Pointer { handle: b }) => {
            (a.is_null() && b.is_null())
                || (a.alloc_id == b.alloc_id
                    && a.offset == b.offset
                    && a.generation == b.generation)
        }
        (VmValue::FuncPtr { function: a }, VmValue::FuncPtr { function: b }) => a == b,
        (VmValue::Closure { function: a, .. }, VmValue::Closure { function: b, .. }) => {
            a.is_none() && b.is_none()
        }
        (VmValue::Map { map_id: a, .. }, VmValue::Map { map_id: b, .. }) => {
            a.is_none() && b.is_none()
        }
        (
            VmValue::Interface {
                concrete_ty: ca,
                payload: pa,
                ..
            },
            VmValue::Interface {
                concrete_ty: cb,
                payload: pb,
                ..
            },
        ) => match (ca, pa, cb, pb) {
            (None, _, None, _) => true,
            (Some(ta), Some(va), Some(tb), Some(vb)) => ta == tb && vm_values_equal(va, vb),
            _ => false,
        },
        (VmValue::Chan { chan_id: a, .. }, VmValue::Chan { chan_id: b, .. }) => a == b,
        (VmValue::Slice { data: a, .. }, VmValue::Slice { data: b, .. }) => {
            a.is_null() && b.is_null()
        }
        (VmValue::Array { elems: a, .. }, VmValue::Array { elems: b, .. }) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| vm_values_equal(x, y))
        }
        (VmValue::Struct { fields: a, .. }, VmValue::Struct { fields: b, .. }) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| vm_values_equal(x, y))
        }
        (
            VmValue::TaggedEnum {
                tag: ta,
                fields: fa,
                ..
            },
            VmValue::TaggedEnum {
                tag: tb,
                fields: fb,
                ..
            },
        ) => {
            ta == tb
                && fa.len() == fb.len()
                && fa.iter().zip(fb).all(|(x, y)| vm_values_equal(x, y))
        }
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum CanonicalMapKey {
    Bool(bool),
    SignedInt(i64),
    UnsignedInt(u64),
    Float(u64, u64), // (total-order bits or u64::MAX for NaN, nan_seq)
    Complex(Box<CanonicalMapKey>, Box<CanonicalMapKey>),
    String(Vec<u8>),
    Pointer(u64, i64, u64),
    Array(Vec<CanonicalMapKey>),
    Struct(Vec<CanonicalMapKey>),
    TaggedEnum(u32, Vec<CanonicalMapKey>),
    Interface(u32, Option<Box<CanonicalMapKey>>),
    Chan(Option<u64>),
}

fn sortable_f32_bits(bits: u32) -> (u64, bool) {
    let f = f32::from_bits(bits);
    if f.is_nan() {
        return (u64::MAX, true);
    }
    let b = if f == 0.0 { 0_u32 } else { bits };
    let ordered = if (b & 0x8000_0000) != 0 {
        !b
    } else {
        b ^ 0x8000_0000
    };
    (u64::from(ordered), false)
}

fn sortable_f64_bits(bits: u64) -> (u64, bool) {
    let f = f64::from_bits(bits);
    if f.is_nan() {
        return (u64::MAX, true);
    }
    let b = if f == 0.0 { 0_u64 } else { bits };
    let ordered = if (b & 0x8000_0000_0000_0000) != 0 {
        !b
    } else {
        b ^ 0x8000_0000_0000_0000
    };
    (ordered, false)
}

/// Converts a verified comparable `VmValue` into a canonical totally-ordered key.
/// Returns `(key, contains_nan)`.
fn canonicalize_map_key(val: &VmValue, nan_seq: u64) -> (CanonicalMapKey, bool) {
    match val {
        VmValue::Bool { value } => (CanonicalMapKey::Bool(*value), false),
        VmValue::Int {
            width,
            signed,
            bits,
        } => {
            if *signed {
                (
                    CanonicalMapKey::SignedInt(sign_extend(*bits, width.bits())),
                    false,
                )
            } else {
                (
                    CanonicalMapKey::UnsignedInt(truncate_bits(*bits, width.bits())),
                    false,
                )
            }
        }
        VmValue::Float32 { bits } => {
            let (ord, is_nan) = sortable_f32_bits(*bits);
            (
                CanonicalMapKey::Float(ord, if is_nan { nan_seq } else { 0 }),
                is_nan,
            )
        }
        VmValue::Float64 { bits } => {
            let (ord, is_nan) = sortable_f64_bits(*bits);
            (
                CanonicalMapKey::Float(ord, if is_nan { nan_seq } else { 0 }),
                is_nan,
            )
        }
        VmValue::Complex64 { re_bits, im_bits } => {
            let (ro, rn) = sortable_f32_bits(*re_bits);
            let (io, in_) = sortable_f32_bits(*im_bits);
            let any_nan = rn || in_;
            (
                CanonicalMapKey::Complex(
                    Box::new(CanonicalMapKey::Float(
                        ro,
                        if any_nan { nan_seq } else { 0 },
                    )),
                    Box::new(CanonicalMapKey::Float(
                        io,
                        if any_nan { nan_seq } else { 0 },
                    )),
                ),
                any_nan,
            )
        }
        VmValue::Complex128 { re_bits, im_bits } => {
            let (ro, rn) = sortable_f64_bits(*re_bits);
            let (io, in_) = sortable_f64_bits(*im_bits);
            let any_nan = rn || in_;
            (
                CanonicalMapKey::Complex(
                    Box::new(CanonicalMapKey::Float(
                        ro,
                        if any_nan { nan_seq } else { 0 },
                    )),
                    Box::new(CanonicalMapKey::Float(
                        io,
                        if any_nan { nan_seq } else { 0 },
                    )),
                ),
                any_nan,
            )
        }
        VmValue::String { bytes } => (CanonicalMapKey::String(bytes.clone()), false),
        VmValue::Pointer { handle } => {
            if handle.is_null() {
                (CanonicalMapKey::Pointer(0, 0, 0), false)
            } else {
                (
                    CanonicalMapKey::Pointer(handle.alloc_id, handle.offset, handle.generation),
                    false,
                )
            }
        }
        VmValue::Array { elems, .. } => {
            let mut out = Vec::with_capacity(elems.len());
            let mut any_nan = false;
            for e in elems {
                let (k, n) = canonicalize_map_key(e, nan_seq);
                any_nan |= n;
                out.push(k);
            }
            (CanonicalMapKey::Array(out), any_nan)
        }
        VmValue::Struct { fields, .. } => {
            let mut out = Vec::with_capacity(fields.len());
            let mut any_nan = false;
            for f in fields {
                let (k, n) = canonicalize_map_key(f, nan_seq);
                any_nan |= n;
                out.push(k);
            }
            (CanonicalMapKey::Struct(out), any_nan)
        }
        VmValue::TaggedEnum { tag, fields, .. } => {
            let mut out = Vec::with_capacity(fields.len());
            let mut any_nan = false;
            for f in fields {
                let (k, n) = canonicalize_map_key(f, nan_seq);
                any_nan |= n;
                out.push(k);
            }
            (CanonicalMapKey::TaggedEnum(*tag, out), any_nan)
        }
        VmValue::Interface {
            concrete_ty,
            payload,
            ..
        } => match (concrete_ty, payload) {
            (Some(ct), Some(p)) => {
                let (k, n) = canonicalize_map_key(p, nan_seq);
                (CanonicalMapKey::Interface(ct.0, Some(Box::new(k))), n)
            }
            _ => (CanonicalMapKey::Interface(0, None), false),
        },
        VmValue::Chan { chan_id, .. } => (CanonicalMapKey::Chan(*chan_id), false),
        _ => unreachable!("verified comparable map key"),
    }
}

struct DeterministicMap {
    entries: BTreeMap<CanonicalMapKey, (VmValue, VmValue)>,
    next_nan_seq: u64,
}

impl DeterministicMap {
    fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            next_nan_seq: 1,
        }
    }

    fn get(&self, key: &VmValue) -> Option<&VmValue> {
        let (ck, has_nan) = canonicalize_map_key(key, 0);
        if has_nan {
            return None;
        }
        self.entries.get(&ck).map(|(_, v)| v)
    }

    fn set(&mut self, key: VmValue, val: VmValue) {
        let seq = self.next_nan_seq;
        let (ck, has_nan) = canonicalize_map_key(&key, seq);
        if has_nan {
            self.next_nan_seq += 1;
        }
        self.entries.insert(ck, (key, val));
    }

    fn delete(&mut self, key: &VmValue) {
        let (ck, has_nan) = canonicalize_map_key(key, 0);
        if !has_nan {
            self.entries.remove(&ck);
        }
    }
}

struct Channel {
    elem_ty: TypeId,
    cap: usize,
    closed: bool,
    buffer: VecDeque<VmValue>,
}

enum ResolvedSelectCase {
    Send {
        chan_id: Option<u64>,
        val: VmValue,
    },
    Recv {
        chan_id: Option<u64>,
        elem_ty: TypeId,
        dst_slot: Option<usize>,
        ok_slot: Option<usize>,
    },
}

enum WaitOp {
    Send { chan_id: Option<u64>, val: VmValue },
    Recv { chan_id: Option<u64>, checked: bool },
    Select { cases: Vec<ResolvedSelectCase> },
}

enum GoroutineState {
    Runnable,
    Blocked {
        wait: WaitOp,
        wait_order: u64,
        source: SourceSpan,
    },
    Finished,
}

struct Goroutine {
    frames: Vec<FrameV2>,
    stack: Vec<VmValue>,
    state: GoroutineState,
    active_panic: Option<(VmValue, SourceSpan)>,
    active_exception: Option<(TypeId, VmValue, SourceSpan)>,
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Finds the earliest (FIFO `wait_order`) goroutine blocked waiting to receive on `cid`.
fn find_blocked_receiver(goroutines: &[Goroutine], cid: u64) -> Option<(usize, Option<usize>)> {
    let mut best: Option<(u64, usize, Option<usize>)> = None;
    for (gid, g) in goroutines.iter().enumerate() {
        if let GoroutineState::Blocked {
            wait, wait_order, ..
        } = &g.state
        {
            match wait {
                WaitOp::Recv {
                    chan_id: Some(c), ..
                } if *c == cid => {
                    if best.is_none_or(|(bo, _, _)| *wait_order < bo) {
                        best = Some((*wait_order, gid, None));
                    }
                }
                WaitOp::Select { cases } => {
                    for (idx, c) in cases.iter().enumerate() {
                        if matches!(
                            c,
                            ResolvedSelectCase::Recv {
                                chan_id: Some(cc),
                                ..
                            } if *cc == cid
                        ) {
                            if best.is_none_or(|(bo, _, _)| *wait_order < bo) {
                                best = Some((*wait_order, gid, Some(idx)));
                            }
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    best.map(|(_, gid, sel)| (gid, sel))
}

/// Finds the earliest (FIFO `wait_order`) goroutine blocked waiting to send on `cid`.
fn find_blocked_sender(goroutines: &[Goroutine], cid: u64) -> Option<(usize, Option<usize>)> {
    let mut best: Option<(u64, usize, Option<usize>)> = None;
    for (gid, g) in goroutines.iter().enumerate() {
        if let GoroutineState::Blocked {
            wait, wait_order, ..
        } = &g.state
        {
            match wait {
                WaitOp::Send {
                    chan_id: Some(c), ..
                } if *c == cid => {
                    if best.is_none_or(|(bo, _, _)| *wait_order < bo) {
                        best = Some((*wait_order, gid, None));
                    }
                }
                WaitOp::Select { cases } => {
                    for (idx, c) in cases.iter().enumerate() {
                        if matches!(
                            c,
                            ResolvedSelectCase::Send {
                                chan_id: Some(cc),
                                ..
                            } if *cc == cid
                        ) {
                            if best.is_none_or(|(bo, _, _)| *wait_order < bo) {
                                best = Some((*wait_order, gid, Some(idx)));
                            }
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    best.map(|(_, gid, sel)| (gid, sel))
}

fn wake_receiver(
    goroutines: &mut [Goroutine],
    ready: &mut VecDeque<usize>,
    target_gid: usize,
    sel_idx: Option<usize>,
    val: VmValue,
    ok: bool,
) {
    let g = &mut goroutines[target_gid];
    let prev = std::mem::replace(&mut g.state, GoroutineState::Runnable);
    match (prev, sel_idx) {
        (
            GoroutineState::Blocked {
                wait: WaitOp::Recv { checked, .. },
                ..
            },
            None,
        ) => {
            g.stack.push(val);
            if checked {
                g.stack.push(VmValue::Bool { value: ok });
            }
        }
        (
            GoroutineState::Blocked {
                wait: WaitOp::Select { cases },
                ..
            },
            Some(idx),
        ) => {
            if let ResolvedSelectCase::Recv {
                dst_slot, ok_slot, ..
            } = &cases[idx]
            {
                if let Some(frame) = g.frames.last_mut() {
                    if let Some(ds) = *dst_slot {
                        frame.locals[ds] = Some(val);
                    }
                    if let Some(os) = *ok_slot {
                        frame.locals[os] = Some(VmValue::Bool { value: ok });
                    }
                }
            }
            g.stack.push(VmValue::Int {
                width: IntWidth::I64,
                signed: true,
                bits: idx as u64,
            });
        }
        _ => unreachable!("mismatched wake_receiver state"),
    }
    ready.push_back(target_gid);
}

fn wake_sender(
    goroutines: &mut [Goroutine],
    ready: &mut VecDeque<usize>,
    target_gid: usize,
    sel_idx: Option<usize>,
) -> VmValue {
    let g = &mut goroutines[target_gid];
    let prev = std::mem::replace(&mut g.state, GoroutineState::Runnable);
    let val = match (prev, sel_idx) {
        (
            GoroutineState::Blocked {
                wait: WaitOp::Send { val, .. },
                ..
            },
            None,
        ) => val,
        (
            GoroutineState::Blocked {
                wait: WaitOp::Select { mut cases },
                ..
            },
            Some(idx),
        ) => {
            g.stack.push(VmValue::Int {
                width: IntWidth::I64,
                signed: true,
                bits: idx as u64,
            });
            match cases.swap_remove(idx) {
                ResolvedSelectCase::Send { val, .. } => val,
                _ => unreachable!(),
            }
        }
        _ => unreachable!("mismatched wake_sender state"),
    };
    ready.push_back(target_gid);
    val
}

fn build_deadlock_diag(goroutines: &[Goroutine]) -> Box<Diagnostic> {
    let mut blocked_spans: Vec<(usize, SourceSpan)> = Vec::new();
    for (gid, g) in goroutines.iter().enumerate() {
        if let GoroutineState::Blocked { source, .. } = &g.state {
            blocked_spans.push((gid, source.clone()));
        }
    }
    let primary = blocked_spans.first().map(|(_, s)| s.clone());
    let mut diag = Diagnostic::runtime_fault(
        "E-VM-DEADLOCK",
        "all goroutines are asleep - deadlock detected deterministically",
        "ensure every channel send/receive has a matching runnable peer or select default",
        primary.as_ref(),
    );
    for (gid, sp) in blocked_spans.iter().skip(1) {
        diag.related.push(RelatedSpan::new(
            sp.file.clone(),
            sp.start,
            sp.end,
            format!("goroutine {gid} blocked here"),
        ));
    }
    diag
}

#[derive(Debug, Clone)]
struct TryHandler {
    catch_block: usize,
    exc_ty: TypeId,
    scope_depth: usize,
    stack_height: usize,
}

struct FrameV2 {
    function: usize,
    block: usize,
    instruction: usize,
    scope_depth: usize,
    locals: Vec<Option<VmValue>>,
    defers: Vec<VmValue>,
    is_defer_frame: bool,
    is_defer_wrapper: bool,
    unwinding: bool,
    recover_block: Option<usize>,
    stack_base: usize,
    // ADR-017: deterministic scope RAII cleanups & structured exceptions
    cleanups: Vec<(usize, VmValue)>,
    try_handlers: Vec<TryHandler>,
    caught_exception: Option<(TypeId, VmValue, SourceSpan)>,
    pending_return: Option<Vec<VmValue>>,
    exc_unwinding: bool,
    is_cleanup_frame: bool,
    is_unwind_cleanup_frame: bool,
}

impl FrameV2 {
    fn new(program: &VerifiedIrV2, function: usize) -> Self {
        Self {
            function,
            block: program.program().functions[function].entry,
            instruction: 0,
            scope_depth: 0,
            locals: vec![None; program.local_count(function)],
            defers: Vec::new(),
            is_defer_frame: false,
            is_defer_wrapper: false,
            unwinding: false,
            recover_block: None,
            stack_base: 0,
            cleanups: Vec::new(),
            try_handlers: Vec::new(),
            caught_exception: None,
            pending_return: None,
            exc_unwinding: false,
            is_cleanup_frame: false,
            is_unwind_cleanup_frame: false,
        }
    }

    fn jump(&mut self, block: usize) {
        self.block = block;
        self.instruction = 0;
    }
}

pub fn execute_v2(program: &VerifiedIrV2, limits: RunLimitsV2) -> DiagnosticResult<Vec<VmValue>> {
    Ok(run_function_v2(program, 0, &[], limits)?.values)
}

pub fn execute_v2_with_output(
    program: &VerifiedIrV2,
    limits: RunLimitsV2,
) -> DiagnosticResult<VmExecResult> {
    run_function_v2(program, 0, &[], limits)
}

pub fn execute_v2_function(
    program: &VerifiedIrV2,
    name: &str,
    arguments: &[VmValue],
    limits: RunLimitsV2,
) -> DiagnosticResult<Vec<VmValue>> {
    Ok(execute_v2_function_with_output(program, name, arguments, limits)?.values)
}

pub fn execute_v2_function_with_output(
    program: &VerifiedIrV2,
    name: &str,
    arguments: &[VmValue],
    limits: RunLimitsV2,
) -> DiagnosticResult<VmExecResult> {
    let (entry, func) = program
        .program()
        .functions
        .iter()
        .enumerate()
        .find(|(_, f)| f.name == name)
        .ok_or_else(|| {
            Diagnostic::project_config(
                "E-VM-FUNCTION",
                format!("program has no function named {name}"),
                "select a function defined in the verified IR v2 program",
            )
        })?;
    let table = &program.program().type_table;
    if func.params.len() != arguments.len()
        || !func
            .params
            .iter()
            .zip(arguments)
            .all(|(param_ty, arg)| arg.matches_type_in(table, *param_ty))
    {
        return Err(Diagnostic::project_config(
            "E-VM-ARGUMENTS",
            format!("arguments do not match the signature of {name}"),
            "supply one value of the declared type per parameter",
        ));
    }
    run_function_v2(program, entry, arguments, limits)
}

fn pop_i64_int(val: VmValue) -> i64 {
    let VmValue::Int {
        width,
        signed,
        bits,
    } = val
    else {
        unreachable!("verified integer operand")
    };
    if signed {
        sign_extend(bits, width.bits())
    } else {
        truncate_bits(bits, width.bits()) as i64
    }
}

fn pop_bounds_index(
    val: VmValue,
    len: usize,
    code: &str,
    source: &SourceSpan,
) -> DiagnosticResult<usize> {
    let VmValue::Int {
        width,
        signed,
        bits,
    } = val
    else {
        unreachable!("verified integer index")
    };
    let oob = || {
        Diagnostic::runtime_fault(
            code,
            format!("index out of bounds for length {len}"),
            "ensure index satisfies 0 <= index < length",
            Some(source),
        )
    };
    if signed {
        let idx = sign_extend(bits, width.bits());
        if idx < 0 || (idx as u64) >= (len as u64) {
            return Err(oob());
        }
        Ok(idx as usize)
    } else {
        let idx = truncate_bits(bits, width.bits());
        if idx >= (len as u64) {
            return Err(oob());
        }
        Ok(idx as usize)
    }
}

fn run_function_v2(
    verified: &VerifiedIrV2,
    entry: usize,
    arguments: &[VmValue],
    limits: RunLimitsV2,
) -> DiagnosticResult<VmExecResult> {
    validate_limits(limits)?;
    let program = verified.program();
    let table = &program.type_table;
    let mut mem = MemoryStore::new(limits.max_memory_bytes);
    let mut dyn_arena = DynArena::new(limits.max_memory_bytes);
    let mut maps: Vec<DeterministicMap> = Vec::new();
    let mut channels: Vec<Channel> = Vec::new();
    let mut stdout_buf: Vec<u8> = Vec::new();
    let mut stderr_buf: Vec<u8> = Vec::new();

    let mut entry_frame = FrameV2::new(verified, entry);
    for (slot, arg) in entry_frame.locals.iter_mut().zip(arguments) {
        *slot = Some(arg.clone());
    }
    let mut goroutines: Vec<Goroutine> = vec![Goroutine {
        frames: Vec::new(),
        stack: Vec::new(),
        state: GoroutineState::Runnable,
        active_panic: None,
        active_exception: None,
    }];
    let mut ready: VecDeque<usize> = VecDeque::new();
    let mut cur_gid: usize = 0;
    let mut frames = vec![entry_frame];
    let mut stack: Vec<VmValue> = Vec::new();
    let mut active_panic: Option<(VmValue, SourceSpan)> = None;
    let mut active_exception: Option<(TypeId, VmValue, SourceSpan)> = None;
    let mut remaining = limits.max_steps;
    let mut quantum_left = limits.quantum_steps;
    let mut total_steps: u64 = 0;
    let mut next_wait_order: u64 = 1;

    loop {
        if quantum_left == 0 && !ready.is_empty() {
            goroutines[cur_gid].frames = std::mem::take(&mut frames);
            goroutines[cur_gid].stack = std::mem::take(&mut stack);
            goroutines[cur_gid].active_panic = active_panic.take();
            goroutines[cur_gid].active_exception = active_exception.take();
            goroutines[cur_gid].state = GoroutineState::Runnable;
            ready.push_back(cur_gid);
            cur_gid = ready.pop_front().expect("non-empty ready queue");
            frames = std::mem::take(&mut goroutines[cur_gid].frames);
            stack = std::mem::take(&mut goroutines[cur_gid].stack);
            active_panic = goroutines[cur_gid].active_panic.take();
            active_exception = goroutines[cur_gid].active_exception.take();
            quantum_left = limits.quantum_steps;
        }
        let frame_depth = frames.len();
        let frame = frames.last_mut().expect("active frame");
        let fn_idx = frame.function;
        let blk_idx = frame.block;
        let func = &program.functions[fn_idx];
        let block = &func.blocks[blk_idx];

        remaining = remaining.checked_sub(1).ok_or_else(|| {
            Diagnostic::project_config(
                "E-VM-BUDGET",
                "execution step budget is exhausted",
                "increase max_steps or inspect program control flow",
            )
        })?;
        total_steps += 1;
        quantum_left = quantum_left.saturating_sub(1);

        if let Some(inst) = block.instructions.get(frame.instruction) {
            frame.instruction += 1;
            match inst {
                InstructionV2::ConstUnit => {}
                InstructionV2::ConstBool(v) => stack.push(VmValue::Bool { value: *v }),
                InstructionV2::ConstInt { ty, bits } => {
                    let TypeKind::Int { width, signed } = *table.get(*ty).expect("verified ty")
                    else {
                        unreachable!()
                    };
                    stack.push(VmValue::Int {
                        width,
                        signed,
                        bits: truncate_bits(*bits, width.bits()),
                    });
                }
                InstructionV2::ConstFloat { ty, bits } => {
                    match *table.get(*ty).expect("verified ty") {
                        TypeKind::Float {
                            width: FloatWidth::F32,
                        } => stack.push(VmValue::Float32 {
                            bits: canonicalize_f32(f32::from_bits(*bits as u32)),
                        }),
                        TypeKind::Float {
                            width: FloatWidth::F64,
                        } => stack.push(VmValue::Float64 {
                            bits: canonicalize_f64(f64::from_bits(*bits)),
                        }),
                        _ => unreachable!(),
                    }
                }
                InstructionV2::ConstComplex {
                    ty,
                    re_bits,
                    im_bits,
                } => match *table.get(*ty).expect("verified ty") {
                    TypeKind::Complex {
                        elem: FloatWidth::F32,
                    } => stack.push(VmValue::Complex64 {
                        re_bits: canonicalize_f32(f32::from_bits(*re_bits as u32)),
                        im_bits: canonicalize_f32(f32::from_bits(*im_bits as u32)),
                    }),
                    TypeKind::Complex {
                        elem: FloatWidth::F64,
                    } => stack.push(VmValue::Complex128 {
                        re_bits: canonicalize_f64(f64::from_bits(*re_bits)),
                        im_bits: canonicalize_f64(f64::from_bits(*im_bits)),
                    }),
                    _ => unreachable!(),
                },
                InstructionV2::ConstString(bytes) => {
                    stack.push(VmValue::String {
                        bytes: bytes.clone(),
                    });
                }
                InstructionV2::ConstNull(ty) => stack.push(zero_value(table, *ty)),
                InstructionV2::ConstFunc { function, .. } => {
                    stack.push(VmValue::FuncPtr {
                        function: Some(*function),
                    });
                }
                InstructionV2::ZeroInit(ty) => stack.push(zero_value(table, *ty)),
                InstructionV2::Local(slot, _) => frame.locals[*slot] = None,
                InstructionV2::LoadLocal(slot) => {
                    stack.push(frame.locals[*slot].clone().expect("verified init local"));
                }
                InstructionV2::StoreLocal(slot) => {
                    frame.locals[*slot] = Some(stack.pop().expect("verified stack"));
                }
                InstructionV2::MakeArray { ty, len } => {
                    let TypeKind::Array { elem, .. } = *table.get(*ty).expect("verified array")
                    else {
                        unreachable!()
                    };
                    let split = stack.len() - (*len as usize);
                    let elems = stack.split_off(split);
                    stack.push(VmValue::Array {
                        elem_ty: elem,
                        elems,
                    });
                }
                InstructionV2::MakeStruct { ty } => {
                    let TypeKind::Struct { fields: defs, .. } =
                        table.get(*ty).expect("verified struct")
                    else {
                        unreachable!()
                    };
                    let split = stack.len() - defs.len();
                    let mut fields = stack.split_off(split);
                    for (val, def) in fields.iter_mut().zip(defs) {
                        if let Some(bf) = def.bitfield {
                            *val = normalize_bitfield(val.clone(), bf);
                        }
                    }
                    stack.push(VmValue::Struct { ty: *ty, fields });
                }
                InstructionV2::MakeUnion { ty, field_idx } => {
                    let TypeKind::Union { fields, size, .. } =
                        table.get(*ty).expect("verified union")
                    else {
                        unreachable!()
                    };
                    let fval = stack.pop().expect("stack");
                    let dummy_span = SourceSpan {
                        file: "union".to_owned(),
                        start: 0,
                        end: 0,
                    };
                    let (bytes, provenance) = encode_union_field(
                        table,
                        &mut mem,
                        *size as usize,
                        fields[*field_idx].ty,
                        &fval,
                        &dummy_span,
                    )?;
                    stack.push(VmValue::Union {
                        ty: *ty,
                        bytes,
                        provenance,
                    });
                }
                InstructionV2::IndexArrayAt { source, .. } => {
                    let idx_val = stack.pop().expect("stack");
                    let VmValue::Array { elems, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let idx = pop_bounds_index(idx_val, elems.len(), "E-VM-ARRAY-BOUNDS", source)?;
                    stack.push(elems[idx].clone());
                }
                InstructionV2::SetArrayElemAt { source, .. } => {
                    let new_val = stack.pop().expect("stack");
                    let idx_val = stack.pop().expect("stack");
                    let VmValue::Array { elem_ty, mut elems } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let idx = pop_bounds_index(idx_val, elems.len(), "E-VM-ARRAY-BOUNDS", source)?;
                    elems[idx] = new_val;
                    stack.push(VmValue::Array { elem_ty, elems });
                }
                InstructionV2::ProjectField { ty, field_idx } => {
                    let VmValue::Struct { fields, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let mut val = fields[*field_idx].clone();
                    if let Some(TypeKind::Struct { fields: defs, .. }) = table.get(*ty) {
                        if let Some(bf) = defs[*field_idx].bitfield {
                            val = normalize_bitfield(val, bf);
                        }
                    }
                    stack.push(val);
                }
                InstructionV2::SetField { ty, field_idx } => {
                    let mut new_val = stack.pop().expect("stack");
                    let VmValue::Struct {
                        ty: sty,
                        mut fields,
                    } = stack.pop().expect("stack")
                    else {
                        unreachable!()
                    };
                    if let Some(TypeKind::Struct { fields: defs, .. }) = table.get(*ty) {
                        if let Some(bf) = defs[*field_idx].bitfield {
                            new_val = normalize_bitfield(new_val, bf);
                        }
                    }
                    fields[*field_idx] = new_val;
                    stack.push(VmValue::Struct { ty: sty, fields });
                }
                InstructionV2::ReadUnionFieldAt {
                    ty,
                    field_idx,
                    source,
                } => {
                    let TypeKind::Union { fields, .. } = table.get(*ty).expect("verified union")
                    else {
                        unreachable!()
                    };
                    let VmValue::Union {
                        bytes, provenance, ..
                    } = stack.pop().expect("stack")
                    else {
                        unreachable!()
                    };
                    let decoded = decode_union_field(
                        table,
                        &mut mem,
                        &bytes,
                        provenance,
                        fields[*field_idx].ty,
                        source,
                    )?;
                    stack.push(decoded);
                }
                InstructionV2::WriteUnionFieldAt {
                    ty,
                    field_idx,
                    source,
                } => {
                    let TypeKind::Union { fields, size, .. } =
                        table.get(*ty).expect("verified union")
                    else {
                        unreachable!()
                    };
                    let new_val = stack.pop().expect("stack");
                    let _old_union = stack.pop().expect("stack");
                    let (bytes, provenance) = encode_union_field(
                        table,
                        &mut mem,
                        *size as usize,
                        fields[*field_idx].ty,
                        &new_val,
                        source,
                    )?;
                    stack.push(VmValue::Union {
                        ty: *ty,
                        bytes,
                        provenance,
                    });
                }
                InstructionV2::WrapNamed { .. } | InstructionV2::UnwrapNamed { .. } => {}
                InstructionV2::ScopeEnter => {
                    frame.scope_depth += 1;
                }
                InstructionV2::ScopeExit => {
                    let cur_scope = frame.scope_depth;
                    let has_cleanup = frame
                        .cleanups
                        .last()
                        .is_some_and(|(sd, _)| *sd >= cur_scope && cur_scope > 0);
                    if has_cleanup {
                        let (_, thunk) = frame.cleanups.pop().expect("cleanup");
                        // Re-execute ScopeExit once this cleanup finishes so all cleanups in the
                        // scope run in strict LIFO order BEFORE stack memory is released!
                        frame.instruction -= 1;
                        let dummy = SourceSpan {
                            file: String::new(),
                            start: 0,
                            end: 0,
                        };
                        push_cleanup_frame(
                            verified,
                            &mut frames,
                            &stack,
                            thunk,
                            limits.max_frames,
                            false,
                            &dummy,
                        )?;
                    } else {
                        mem.release_scope(frame_depth, cur_scope);
                        frame.scope_depth = cur_scope.saturating_sub(1);
                    }
                }
                InstructionV2::StackAllocAt {
                    ptr_ty,
                    count_on_stack,
                    readonly,
                    source,
                } => {
                    let TypeKind::Pointer { target, .. } = *table.get(*ptr_ty).expect("ptr") else {
                        unreachable!()
                    };
                    let count: usize = if *count_on_stack {
                        let c = pop_i64_int(stack.pop().expect("stack"));
                        if c <= 0 {
                            return Err(Diagnostic::runtime_fault(
                                "E-VM-ARRAY-BOUNDS",
                                format!("VLA length must be positive, got {c}"),
                                "ensure VLA length is > 0",
                                Some(source),
                            ));
                        }
                        c as usize
                    } else {
                        1
                    };
                    let esize = table.size_of(target).unwrap_or(1) as usize;
                    let align = table.align_of(target).unwrap_or(1) as usize;
                    let total = esize.checked_mul(count).ok_or_else(|| {
                        Diagnostic::runtime_fault(
                            "E-VM-MEMORY-BUDGET",
                            "allocation size overflow",
                            "reduce allocation element count",
                            Some(source),
                        )
                    })?;
                    let handle = mem.alloc(
                        total,
                        align,
                        AllocKind::StackScope {
                            frame_depth,
                            scope_depth: frame.scope_depth,
                        },
                        false, // caller marks readonly after initialization if needed, or handles via const
                        source,
                    )?;
                    if *readonly {
                        mem.mark_readonly(handle);
                    }
                    stack.push(VmValue::Pointer { handle });
                }
                InstructionV2::HeapAllocAt {
                    ptr_ty,
                    count_on_stack,
                    source,
                } => {
                    let TypeKind::Pointer { target, .. } = *table.get(*ptr_ty).expect("ptr") else {
                        unreachable!()
                    };
                    let count: usize = if *count_on_stack {
                        let c = pop_i64_int(stack.pop().expect("stack"));
                        if c < 0 {
                            return Err(Diagnostic::runtime_fault(
                                "E-VM-MEMORY-BUDGET",
                                "heap allocation count cannot be negative",
                                "pass a non-negative allocation count",
                                Some(source),
                            ));
                        }
                        c as usize
                    } else {
                        1
                    };
                    let esize = table.size_of(target).unwrap_or(1) as usize;
                    let align = table.align_of(target).unwrap_or(1) as usize;
                    let total = esize.checked_mul(count).ok_or_else(|| {
                        Diagnostic::runtime_fault(
                            "E-VM-MEMORY-BUDGET",
                            "heap allocation size overflow",
                            "reduce allocation size",
                            Some(source),
                        )
                    })?;
                    let handle = mem.alloc(total, align, AllocKind::Heap, false, source)?;
                    stack.push(VmValue::Pointer { handle });
                }
                InstructionV2::HeapFreeAt { source, .. } => {
                    let VmValue::Pointer { handle } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    mem.free(handle, source)?;
                }
                InstructionV2::MarkReadonly { .. } => {
                    let VmValue::Pointer { handle } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    mem.mark_readonly(handle);
                }
                InstructionV2::LoadPtrAt { ptr_ty, source, .. } => {
                    let TypeKind::Pointer { target, .. } = *table.get(*ptr_ty).expect("ptr") else {
                        unreachable!()
                    };
                    let VmValue::Pointer { handle } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let val = load_value_from_mem(table, &mem, handle, target, source)?;
                    stack.push(val);
                }
                InstructionV2::StorePtrAt { ptr_ty, source, .. } => {
                    let TypeKind::Pointer { target, .. } = *table.get(*ptr_ty).expect("ptr") else {
                        unreachable!()
                    };
                    let val = stack.pop().expect("stack");
                    let VmValue::Pointer { handle } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    store_value_to_mem(table, &mut mem, handle, target, &val, source)?;
                }
                InstructionV2::PtrAddAt { ptr_ty, source } => {
                    let TypeKind::Pointer { target, .. } = *table.get(*ptr_ty).expect("ptr") else {
                        unreachable!()
                    };
                    let delta = pop_i64_int(stack.pop().expect("stack"));
                    let VmValue::Pointer { handle } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let esize = table.size_of(target).unwrap_or(1) as i64;
                    let byte_delta = delta.checked_mul(esize).ok_or_else(|| {
                        Diagnostic::runtime_fault(
                            "E-VM-PTR-BOUNDS",
                            "pointer arithmetic byte offset overflow",
                            "keep pointer offsets within allocation bounds",
                            Some(source),
                        )
                    })?;
                    let new_handle = mem.ptr_add(handle, byte_delta, source)?;
                    stack.push(VmValue::Pointer { handle: new_handle });
                }
                InstructionV2::PtrDiffAt { ptr_ty, source } => {
                    let TypeKind::Pointer { target, .. } = *table.get(*ptr_ty).expect("ptr") else {
                        unreachable!()
                    };
                    let VmValue::Pointer { handle: rhs } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let VmValue::Pointer { handle: lhs } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let byte_diff = mem.ptr_diff_bytes(lhs, rhs, source)?;
                    let esize = (table.size_of(target).unwrap_or(1) as i64).max(1);
                    stack.push(VmValue::Int {
                        width: IntWidth::I64,
                        signed: true,
                        bits: (byte_diff / esize) as u64,
                    });
                }
                InstructionV2::FieldPtr {
                    ptr_ty, field_idx, ..
                } => {
                    let TypeKind::Pointer { target, .. } = *table.get(*ptr_ty).expect("ptr") else {
                        unreachable!()
                    };
                    let VmValue::Pointer { handle } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let resolved = table.unwrap_named(target);
                    let byte_off = match table.get(resolved).expect("target") {
                        TypeKind::Struct { fields, .. } => fields[*field_idx].byte_offset as i64,
                        TypeKind::Union { .. } => 0,
                        _ => unreachable!(),
                    };
                    let out = if handle.is_null() {
                        handle
                    } else {
                        PtrHandle {
                            offset: handle.offset + byte_off,
                            ..handle
                        }
                    };
                    stack.push(VmValue::Pointer { handle: out });
                }
                InstructionV2::SliceMakeAt {
                    slice_ty,
                    has_cap,
                    source,
                } => {
                    let TypeKind::Slice { elem } = *table.get(*slice_ty).expect("slice") else {
                        unreachable!()
                    };
                    let cap_i64 = if *has_cap {
                        Some(pop_i64_int(stack.pop().expect("stack")))
                    } else {
                        None
                    };
                    let len_i64 = pop_i64_int(stack.pop().expect("stack"));
                    let cap_val = cap_i64.unwrap_or(len_i64);
                    if len_i64 < 0 || cap_val < 0 || len_i64 > cap_val {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-SLICE-CAP",
                            format!("invalid make slice len={len_i64} cap={cap_val}"),
                            "ensure 0 <= len <= cap",
                            Some(source),
                        ));
                    }
                    let len = len_i64 as usize;
                    let cap = cap_val as usize;
                    let esize = table.size_of(elem).unwrap_or(1) as usize;
                    let align = table.align_of(elem).unwrap_or(1) as usize;
                    let total = esize.max(1).checked_mul(cap).ok_or_else(|| {
                        Diagnostic::runtime_fault(
                            "E-VM-MEMORY-BUDGET",
                            "slice capacity overflow",
                            "reduce slice capacity",
                            Some(source),
                        )
                    })?;
                    if total > limits.max_memory_bytes {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-MEMORY-BUDGET",
                            "slice allocation exceeds max_memory_bytes",
                            "reduce slice capacity or increase max_memory_bytes",
                            Some(source),
                        ));
                    }
                    let alloc_bytes = esize.checked_mul(cap).unwrap_or(0);
                    let data =
                        mem.alloc(alloc_bytes, align, AllocKind::SliceBacking, false, source)?;
                    stack.push(VmValue::Slice {
                        elem_ty: elem,
                        data,
                        len,
                        cap,
                    });
                }
                InstructionV2::SliceSubAt {
                    slice_ty,
                    has_max,
                    source,
                } => {
                    let TypeKind::Slice { elem } = *table.get(*slice_ty).expect("slice") else {
                        unreachable!()
                    };
                    let max_opt = if *has_max {
                        Some(pop_i64_int(stack.pop().expect("stack")))
                    } else {
                        None
                    };
                    let high_i = pop_i64_int(stack.pop().expect("stack"));
                    let low_i = pop_i64_int(stack.pop().expect("stack"));
                    let VmValue::Slice {
                        data, len: _, cap, ..
                    } = stack.pop().expect("stack")
                    else {
                        unreachable!()
                    };
                    let max_i = max_opt.unwrap_or(cap as i64);
                    if low_i < 0 || high_i < low_i || max_i < high_i || max_i > (cap as i64) {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-SLICE-BOUNDS",
                            format!(
                                "slice bounds [{low_i}:{high_i}:{max_i}] out of range for cap {cap}"
                            ),
                            "ensure 0 <= low <= high <= max <= cap",
                            Some(source),
                        ));
                    }
                    let low = low_i as usize;
                    let high = high_i as usize;
                    let max = max_i as usize;
                    let esize = table.size_of(elem).unwrap_or(1) as i64;
                    let new_data = if data.is_null() {
                        data
                    } else {
                        let byte_delta = (low as i64).checked_mul(esize).ok_or_else(|| {
                            Diagnostic::runtime_fault(
                                "E-VM-SLICE-BOUNDS",
                                "slice offset overflow",
                                "keep slice indices within memory bounds",
                                Some(source),
                            )
                        })?;
                        let new_off = data.offset.checked_add(byte_delta).ok_or_else(|| {
                            Diagnostic::runtime_fault(
                                "E-VM-SLICE-BOUNDS",
                                "slice offset overflow",
                                "keep slice indices within memory bounds",
                                Some(source),
                            )
                        })?;
                        PtrHandle {
                            offset: new_off,
                            ..data
                        }
                    };
                    stack.push(VmValue::Slice {
                        elem_ty: elem,
                        data: new_data,
                        len: high - low,
                        cap: max - low,
                    });
                }
                InstructionV2::SliceLen(_) => {
                    let VmValue::Slice { len, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    stack.push(VmValue::Int {
                        width: IntWidth::I64,
                        signed: true,
                        bits: len as u64,
                    });
                }
                InstructionV2::SliceCap(_) => {
                    let VmValue::Slice { cap, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    stack.push(VmValue::Int {
                        width: IntWidth::I64,
                        signed: true,
                        bits: cap as u64,
                    });
                }
                InstructionV2::SliceGetAt { slice_ty, source } => {
                    let TypeKind::Slice { elem } = *table.get(*slice_ty).expect("slice") else {
                        unreachable!()
                    };
                    let idx_val = stack.pop().expect("stack");
                    let VmValue::Slice { data, len, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let idx = pop_bounds_index(idx_val, len, "E-VM-SLICE-BOUNDS", source)?;
                    let esize = table.size_of(elem).unwrap_or(1) as i64;
                    let delta = (idx as i64)
                        .checked_mul(esize)
                        .and_then(|d| data.offset.checked_add(d))
                        .ok_or_else(|| {
                            Diagnostic::runtime_fault(
                                "E-VM-SLICE-BOUNDS",
                                "slice index byte offset overflow",
                                "keep slice index within bounds",
                                Some(source),
                            )
                        })?;
                    let ep = PtrHandle {
                        offset: delta,
                        ..data
                    };
                    let val = load_value_from_mem(table, &mem, ep, elem, source)?;
                    stack.push(val);
                }
                InstructionV2::SliceSetAt { slice_ty, source } => {
                    let TypeKind::Slice { elem } = *table.get(*slice_ty).expect("slice") else {
                        unreachable!()
                    };
                    let val = stack.pop().expect("stack");
                    let idx_val = stack.pop().expect("stack");
                    let VmValue::Slice { data, len, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let idx = pop_bounds_index(idx_val, len, "E-VM-SLICE-BOUNDS", source)?;
                    let esize = table.size_of(elem).unwrap_or(1) as i64;
                    let delta = (idx as i64)
                        .checked_mul(esize)
                        .and_then(|d| data.offset.checked_add(d))
                        .ok_or_else(|| {
                            Diagnostic::runtime_fault(
                                "E-VM-SLICE-BOUNDS",
                                "slice index byte offset overflow",
                                "keep slice index within bounds",
                                Some(source),
                            )
                        })?;
                    let ep = PtrHandle {
                        offset: delta,
                        ..data
                    };
                    store_value_to_mem(table, &mut mem, ep, elem, &val, source)?;
                }
                InstructionV2::SliceAppendAt { slice_ty, source } => {
                    let TypeKind::Slice { elem } = *table.get(*slice_ty).expect("slice") else {
                        unreachable!()
                    };
                    let val = stack.pop().expect("stack");
                    let VmValue::Slice {
                        mut data,
                        len,
                        mut cap,
                        ..
                    } = stack.pop().expect("stack")
                    else {
                        unreachable!()
                    };
                    let esize = table.size_of(elem).unwrap_or(1) as usize;
                    let align = table.align_of(elem).unwrap_or(1) as usize;
                    if len >= cap || data.is_null() {
                        let new_cap = (cap.saturating_mul(2)).max(1);
                        let new_bytes = esize.checked_mul(new_cap).ok_or_else(|| {
                            Diagnostic::runtime_fault(
                                "E-VM-MEMORY-BUDGET",
                                "slice growth overflow",
                                "reduce slice append count",
                                Some(source),
                            )
                        })?;
                        let new_data =
                            mem.alloc(new_bytes, align, AllocKind::SliceBacking, false, source)?;
                        if len > 0 && !data.is_null() {
                            mem.copy_within_or_between(new_data, data, len * esize, source)?;
                        }
                        data = new_data;
                        cap = new_cap;
                    }
                    let ep = PtrHandle {
                        offset: data.offset + (len as i64) * (esize as i64),
                        ..data
                    };
                    store_value_to_mem(table, &mut mem, ep, elem, &val, source)?;
                    stack.push(VmValue::Slice {
                        elem_ty: elem,
                        data,
                        len: len + 1,
                        cap,
                    });
                }
                InstructionV2::SliceCopyAt { slice_ty, source } => {
                    let TypeKind::Slice { elem } = *table.get(*slice_ty).expect("slice") else {
                        unreachable!()
                    };
                    let VmValue::Slice {
                        data: src_data,
                        len: src_len,
                        ..
                    } = stack.pop().expect("stack")
                    else {
                        unreachable!()
                    };
                    let VmValue::Slice {
                        data: dst_data,
                        len: dst_len,
                        ..
                    } = stack.pop().expect("stack")
                    else {
                        unreachable!()
                    };
                    let count = dst_len.min(src_len);
                    let esize = table.size_of(elem).unwrap_or(1) as usize;
                    if count > 0 {
                        mem.copy_within_or_between(dst_data, src_data, count * esize, source)?;
                    }
                    stack.push(VmValue::Int {
                        width: IntWidth::I64,
                        signed: true,
                        bits: count as u64,
                    });
                }
                InstructionV2::StringLen => {
                    let VmValue::String { bytes } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    stack.push(VmValue::Int {
                        width: IntWidth::I64,
                        signed: true,
                        bits: bytes.len() as u64,
                    });
                }
                InstructionV2::StringIndexAt { source } => {
                    let idx_val = stack.pop().expect("stack");
                    let VmValue::String { bytes } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let idx = pop_bounds_index(idx_val, bytes.len(), "E-VM-STRING-BOUNDS", source)?;
                    stack.push(VmValue::Int {
                        width: IntWidth::I8,
                        signed: false,
                        bits: u64::from(bytes[idx]),
                    });
                }
                InstructionV2::StringSliceAt { source } => {
                    let high_i = pop_i64_int(stack.pop().expect("stack"));
                    let low_i = pop_i64_int(stack.pop().expect("stack"));
                    let VmValue::String { bytes } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    if low_i < 0 || high_i < low_i || (high_i as u64) > (bytes.len() as u64) {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-STRING-BOUNDS",
                            format!(
                                "string slice [{low_i}:{high_i}] out of range for length {}",
                                bytes.len()
                            ),
                            "ensure 0 <= low <= high <= len(s)",
                            Some(source),
                        ));
                    }
                    stack.push(VmValue::String {
                        bytes: bytes[low_i as usize..high_i as usize].to_vec(),
                    });
                }
                InstructionV2::StringConcatAt { source } => {
                    let VmValue::String { bytes: rhs } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let VmValue::String { mut bytes } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    if bytes.len().saturating_add(rhs.len()) > limits.max_memory_bytes {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-MEMORY-BUDGET",
                            "string concatenation exceeds max_memory_bytes",
                            "reduce string size",
                            Some(source),
                        ));
                    }
                    bytes.extend_from_slice(&rhs);
                    stack.push(VmValue::String { bytes });
                }
                InstructionV2::IntOpAt {
                    ty,
                    op,
                    overflow,
                    source,
                } => {
                    let TypeKind::Int { width, signed } = *table.get(*ty).expect("verified ty")
                    else {
                        unreachable!()
                    };
                    let policy = match overflow {
                        OverflowMode::Checked => IntOverflowPolicy::C11SignedChecked,
                        OverflowMode::UnsignedWrap => IntOverflowPolicy::C11UnsignedWrap,
                        OverflowMode::Wrapping => IntOverflowPolicy::GoWrapping,
                    };
                    let (lhs_bits, rhs_bits) = match op {
                        IntOp::Neg | IntOp::BitNot => {
                            let VmValue::Int { bits, .. } = stack.pop().expect("stack") else {
                                unreachable!()
                            };
                            (bits, 0)
                        }
                        IntOp::Shl | IntOp::Shr => {
                            let VmValue::Int {
                                width: rw,
                                signed: rs,
                                bits: rb,
                            } = stack.pop().expect("stack")
                            else {
                                unreachable!()
                            };
                            let VmValue::Int { bits: lb, .. } = stack.pop().expect("stack") else {
                                unreachable!()
                            };
                            let shift_i64: u64 = if rs {
                                sign_extend(rb, rw.bits()) as u64
                            } else {
                                truncate_bits(rb, rw.bits()).min(64)
                            };
                            (lb, shift_i64)
                        }
                        _ => {
                            let VmValue::Int { bits: rb, .. } = stack.pop().expect("stack") else {
                                unreachable!()
                            };
                            let VmValue::Int { bits: lb, .. } = stack.pop().expect("stack") else {
                                unreachable!()
                            };
                            (lb, rb)
                        }
                    };
                    let res = eval_int_op(
                        width.bits(),
                        signed,
                        to_num_int_op(*op),
                        policy,
                        lhs_bits,
                        rhs_bits,
                    )
                    .map_err(|fault| int_fault_diag(fault, source))?;
                    stack.push(VmValue::Int {
                        width,
                        signed,
                        bits: res,
                    });
                }
                InstructionV2::FloatOpAt { ty, op, .. } => {
                    match *table.get(*ty).expect("verified ty") {
                        TypeKind::Float {
                            width: FloatWidth::F32,
                        } => {
                            let (l, r) = if *op == FloatOp::Neg {
                                let VmValue::Float32 { bits } = stack.pop().expect("stack") else {
                                    unreachable!()
                                };
                                (bits, 0)
                            } else {
                                let VmValue::Float32 { bits: rb } = stack.pop().expect("stack")
                                else {
                                    unreachable!()
                                };
                                let VmValue::Float32 { bits: lb } = stack.pop().expect("stack")
                                else {
                                    unreachable!()
                                };
                                (lb, rb)
                            };
                            stack.push(VmValue::Float32 {
                                bits: eval_f32_op(to_num_float_op(*op), l, r),
                            });
                        }
                        TypeKind::Float {
                            width: FloatWidth::F64,
                        } => {
                            let (l, r) = if *op == FloatOp::Neg {
                                let VmValue::Float64 { bits } = stack.pop().expect("stack") else {
                                    unreachable!()
                                };
                                (bits, 0)
                            } else {
                                let VmValue::Float64 { bits: rb } = stack.pop().expect("stack")
                                else {
                                    unreachable!()
                                };
                                let VmValue::Float64 { bits: lb } = stack.pop().expect("stack")
                                else {
                                    unreachable!()
                                };
                                (lb, rb)
                            };
                            stack.push(VmValue::Float64 {
                                bits: eval_f64_op(to_num_float_op(*op), l, r),
                            });
                        }
                        _ => unreachable!(),
                    }
                }
                InstructionV2::ComplexOpAt { ty, op, .. } => {
                    let TypeKind::Complex { elem } = *table.get(*ty).expect("verified ty") else {
                        unreachable!()
                    };
                    eval_complex_inst(elem, *op, &mut stack);
                }
                InstructionV2::CompareAt { ty, op, source } => {
                    let rhs = stack.pop().expect("stack");
                    let lhs = stack.pop().expect("stack");
                    let res = match op {
                        CompareOpV2::Eq => vm_values_equal(&lhs, &rhs),
                        CompareOpV2::Ne => !vm_values_equal(&lhs, &rhs),
                        _ => {
                            let cmp = to_num_cmp(*op);
                            let resolved = table.unwrap_named(*ty);
                            match (table.get(resolved).expect("verified ty"), lhs, rhs) {
                                (
                                    TypeKind::Int { width, signed },
                                    VmValue::Int { bits: l, .. },
                                    VmValue::Int { bits: r, .. },
                                ) => eval_int_cmp(width.bits(), *signed, cmp, l, r),
                                (
                                    TypeKind::Float {
                                        width: FloatWidth::F32,
                                    },
                                    VmValue::Float32 { bits: l },
                                    VmValue::Float32 { bits: r },
                                ) => eval_f32_cmp(cmp, l, r),
                                (
                                    TypeKind::Float {
                                        width: FloatWidth::F64,
                                    },
                                    VmValue::Float64 { bits: l },
                                    VmValue::Float64 { bits: r },
                                ) => eval_f64_cmp(cmp, l, r),
                                (
                                    TypeKind::String,
                                    VmValue::String { bytes: l },
                                    VmValue::String { bytes: r },
                                ) => match op {
                                    CompareOpV2::Lt => l < r,
                                    CompareOpV2::Le => l <= r,
                                    CompareOpV2::Gt => l > r,
                                    CompareOpV2::Ge => l >= r,
                                    _ => unreachable!(),
                                },
                                (
                                    TypeKind::Pointer { .. },
                                    VmValue::Pointer { handle: l },
                                    VmValue::Pointer { handle: r },
                                ) => {
                                    let diff = mem.ptr_diff_bytes(l, r, source)?;
                                    match op {
                                        CompareOpV2::Lt => diff < 0,
                                        CompareOpV2::Le => diff <= 0,
                                        CompareOpV2::Gt => diff > 0,
                                        CompareOpV2::Ge => diff >= 0,
                                        _ => unreachable!(),
                                    }
                                }
                                _ => unreachable!(),
                            }
                        }
                    };
                    stack.push(VmValue::Bool { value: res });
                }
                InstructionV2::Not => {
                    let VmValue::Bool { value } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    stack.push(VmValue::Bool { value: !value });
                }
                InstructionV2::CastAt {
                    to, mode, source, ..
                } => {
                    let val = stack.pop().expect("stack");
                    let to_kind = table.get(*to).expect("verified to");
                    let converted = eval_cast(table, &mut mem, val, to_kind, *mode, source)?;
                    stack.push(converted);
                }
                InstructionV2::CallDirect { function: callee } => {
                    if frames.len() == limits.max_frames {
                        return Err(Diagnostic::project_config(
                            "E-VM-FRAME-BUDGET",
                            "execution call depth budget is exhausted",
                            "increase max_frames or inspect recursive calls",
                        ));
                    }
                    let mut called = FrameV2::new(verified, *callee);
                    let count = program.functions[*callee].params.len();
                    for param in called.locals[..count].iter_mut().rev() {
                        *param = Some(stack.pop().expect("stack"));
                    }
                    called.is_defer_frame = frames.last().is_some_and(|f| f.is_defer_wrapper);
                    called.stack_base = stack.len();
                    frames.push(called);
                }
                InstructionV2::CallExtern { .. } => {
                    unreachable!("unlinked CallExtern is rejected by verify_ir_v2")
                }
                InstructionV2::CallIndirectAt { func_ty, source } => {
                    let TypeKind::Func { params, .. } =
                        table.get(table.unwrap_named(*func_ty)).expect("func ty")
                    else {
                        unreachable!()
                    };
                    let argc = params.len();
                    let arg_split = stack.len() - argc;
                    let args = stack.split_off(arg_split);
                    let (function, env) = match stack.pop().expect("stack") {
                        VmValue::FuncPtr { function } => (function, None),
                        VmValue::Closure { function, env } => (function, env),
                        _ => unreachable!(),
                    };
                    let Some(callee) = function else {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-NULL-CALL",
                            "attempted indirect call through NULL/nil function pointer",
                            "check function pointer before calling",
                            Some(source),
                        ));
                    };
                    if frames.len() == limits.max_frames {
                        return Err(Diagnostic::project_config(
                            "E-VM-FRAME-BUDGET",
                            "execution call depth budget is exhausted",
                            "increase max_frames or inspect recursive calls",
                        ));
                    }
                    let mut called = FrameV2::new(verified, callee);
                    let mut slot_idx = 0;
                    if let Some(handle) = env {
                        called.locals[0] = Some(VmValue::Pointer { handle });
                        slot_idx = 1;
                    }
                    for (slot, arg) in called.locals[slot_idx..slot_idx + argc]
                        .iter_mut()
                        .zip(args)
                    {
                        *slot = Some(arg);
                    }
                    called.is_defer_frame = frames.last().is_some_and(|f| f.is_defer_wrapper);
                    called.stack_base = stack.len();
                    frames.push(called);
                }
                InstructionV2::MapMake { map_ty } => {
                    let resolved = table.unwrap_named(*map_ty);
                    let id = (maps.len() as u64) + 1;
                    maps.push(DeterministicMap::new());
                    stack.push(VmValue::Map {
                        ty: resolved,
                        map_id: Some(id),
                    });
                }
                InstructionV2::MapGetAt { map_ty, .. } => {
                    let TypeKind::Map { value: val_ty, .. } =
                        *table.get(table.unwrap_named(*map_ty)).expect("map ty")
                    else {
                        unreachable!()
                    };
                    let key = stack.pop().expect("stack");
                    let VmValue::Map { map_id, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    if let Some(id) = map_id {
                        if let Some(val) = maps[(id - 1) as usize].get(&key).cloned() {
                            stack.push(val);
                            stack.push(VmValue::Bool { value: true });
                        } else {
                            stack.push(zero_value(table, val_ty));
                            stack.push(VmValue::Bool { value: false });
                        }
                    } else {
                        stack.push(zero_value(table, val_ty));
                        stack.push(VmValue::Bool { value: false });
                    }
                }
                InstructionV2::MapSetAt { source, .. } => {
                    let val = stack.pop().expect("stack");
                    let key = stack.pop().expect("stack");
                    let VmValue::Map { map_id, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let Some(id) = map_id else {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-NIL-MAP-WRITE",
                            "assignment to entry in nil map",
                            "initialize the map with make(map[K]V) or a map literal before writing",
                            Some(source),
                        ));
                    };
                    let total_entries: usize = maps.iter().map(|m| m.entries.len()).sum();
                    if total_entries.saturating_add(1).saturating_mul(64) > limits.max_memory_bytes
                    {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-MEMORY-BUDGET",
                            "map storage exceeds max_memory_bytes budget",
                            "reduce map entries or increase max_memory_bytes",
                            Some(source),
                        ));
                    }
                    maps[(id - 1) as usize].set(key, val);
                }
                InstructionV2::MapDeleteAt { .. } => {
                    let key = stack.pop().expect("stack");
                    let VmValue::Map { map_id, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    if let Some(id) = map_id {
                        maps[(id - 1) as usize].delete(&key);
                    }
                }
                InstructionV2::MapLen(_) => {
                    let VmValue::Map { map_id, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let len = map_id.map_or(0, |id| maps[(id - 1) as usize].entries.len());
                    stack.push(VmValue::Int {
                        width: IntWidth::I64,
                        signed: true,
                        bits: len as u64,
                    });
                }
                InstructionV2::MapEntriesAt {
                    map_ty,
                    keys_slice_ty,
                    vals_slice_ty,
                    source,
                } => {
                    let TypeKind::Map {
                        key: key_ty,
                        value: val_ty,
                    } = *table.get(table.unwrap_named(*map_ty)).expect("map ty")
                    else {
                        unreachable!()
                    };
                    let VmValue::Map { map_id, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let entries: Vec<(VmValue, VmValue)> = map_id
                        .map(|id| maps[(id - 1) as usize].entries.values().cloned().collect())
                        .unwrap_or_default();
                    let count = entries.len();
                    let ksize = table.size_of(key_ty).unwrap_or(1).max(1) as usize;
                    let kalign = table.align_of(key_ty).unwrap_or(1).max(1) as usize;
                    let vsize = table.size_of(val_ty).unwrap_or(1).max(1) as usize;
                    let valign = table.align_of(val_ty).unwrap_or(1).max(1) as usize;
                    let (kdata, vdata) = if count == 0 {
                        (PtrHandle::null(), PtrHandle::null())
                    } else {
                        let kd = mem.alloc(
                            count * ksize,
                            kalign,
                            AllocKind::SliceBacking,
                            false,
                            source,
                        )?;
                        let vd = mem.alloc(
                            count * vsize,
                            valign,
                            AllocKind::SliceBacking,
                            false,
                            source,
                        )?;
                        for (i, (k, v)) in entries.iter().enumerate() {
                            let kp = PtrHandle {
                                offset: kd.offset + (i as i64) * (ksize as i64),
                                ..kd
                            };
                            let vp = PtrHandle {
                                offset: vd.offset + (i as i64) * (vsize as i64),
                                ..vd
                            };
                            store_value_to_mem(table, &mut mem, kp, key_ty, k, source)?;
                            store_value_to_mem(table, &mut mem, vp, val_ty, v, source)?;
                        }
                        (kd, vd)
                    };
                    let _ = (keys_slice_ty, vals_slice_ty);
                    stack.push(VmValue::Slice {
                        elem_ty: key_ty,
                        data: kdata,
                        len: count,
                        cap: count,
                    });
                    stack.push(VmValue::Slice {
                        elem_ty: val_ty,
                        data: vdata,
                        len: count,
                        cap: count,
                    });
                }
                InstructionV2::MakeClosure {
                    function,
                    env_ptr_ty,
                    ..
                } => {
                    let env = if env_ptr_ty.is_some() {
                        let VmValue::Pointer { handle } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        Some(handle)
                    } else {
                        None
                    };
                    stack.push(VmValue::Closure {
                        function: Some(*function),
                        env,
                    });
                }
                InstructionV2::MakeInterface {
                    concrete_ty,
                    itable_idx,
                    ..
                } => {
                    let val = stack.pop().expect("stack");
                    stack.push(VmValue::Interface {
                        concrete_ty: Some(*concrete_ty),
                        itable_idx: *itable_idx,
                        payload: Some(Box::new(val)),
                    });
                }
                InstructionV2::WidenInterface { dst_iface_ty, .. } => {
                    let VmValue::Interface {
                        concrete_ty,
                        payload,
                        ..
                    } = stack.pop().expect("stack")
                    else {
                        unreachable!()
                    };
                    let dst_resolved = table.unwrap_named(*dst_iface_ty);
                    let TypeKind::Interface { methods, .. } =
                        table.get(dst_resolved).expect("dst iface")
                    else {
                        unreachable!()
                    };
                    match (concrete_ty, payload) {
                        (Some(ct), Some(p)) => {
                            let new_it = if methods.is_empty() {
                                None
                            } else {
                                program.itables.iter().position(|it| {
                                    table.unwrap_named(it.interface_ty) == dst_resolved
                                        && it.concrete_ty == ct
                                })
                            };
                            stack.push(VmValue::Interface {
                                concrete_ty: Some(ct),
                                itable_idx: new_it,
                                payload: Some(p),
                            });
                        }
                        _ => stack.push(VmValue::Interface {
                            concrete_ty: None,
                            itable_idx: None,
                            payload: None,
                        }),
                    }
                }
                InstructionV2::CallInterfaceAt {
                    iface_ty,
                    method_idx,
                    source,
                } => {
                    let TypeKind::Interface { methods, .. } =
                        table.get(table.unwrap_named(*iface_ty)).expect("iface ty")
                    else {
                        unreachable!()
                    };
                    let argc = methods[*method_idx].params.len();
                    let arg_split = stack.len() - argc;
                    let args = stack.split_off(arg_split);
                    let VmValue::Interface {
                        itable_idx,
                        payload,
                        ..
                    } = stack.pop().expect("stack")
                    else {
                        unreachable!()
                    };
                    let (Some(it_idx), Some(recv)) = (itable_idx, payload) else {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-NIL-INTERFACE",
                            "method call on nil interface value",
                            "ensure the interface value holds a non-nil concrete value before calling",
                            Some(source),
                        ));
                    };
                    let callee = program.itables[it_idx].methods[*method_idx];
                    if frames.len() == limits.max_frames {
                        return Err(Diagnostic::project_config(
                            "E-VM-FRAME-BUDGET",
                            "execution call depth budget is exhausted",
                            "increase max_frames or inspect recursive calls",
                        ));
                    }
                    let mut called = FrameV2::new(verified, callee);
                    called.locals[0] = Some(*recv);
                    for (slot, arg) in called.locals[1..1 + argc].iter_mut().zip(args) {
                        *slot = Some(arg);
                    }
                    called.is_defer_frame = frames.last().is_some_and(|f| f.is_defer_wrapper);
                    called.stack_base = stack.len();
                    frames.push(called);
                }
                InstructionV2::TypeAssertAt {
                    target_ty,
                    checked,
                    source,
                    ..
                } => {
                    let VmValue::Interface {
                        concrete_ty,
                        payload,
                        ..
                    } = stack.pop().expect("stack")
                    else {
                        unreachable!()
                    };
                    let target_resolved = table.unwrap_named(*target_ty);
                    let target_is_iface =
                        matches!(table.get(target_resolved), Some(TypeKind::Interface { .. }));
                    let matched: Option<VmValue> = match (concrete_ty, payload) {
                        (Some(ct), Some(p)) if target_is_iface => {
                            let TypeKind::Interface { methods, .. } =
                                table.get(target_resolved).expect("iface")
                            else {
                                unreachable!()
                            };
                            if methods.is_empty() {
                                Some(VmValue::Interface {
                                    concrete_ty: Some(ct),
                                    itable_idx: None,
                                    payload: Some(p),
                                })
                            } else {
                                program
                                    .itables
                                    .iter()
                                    .position(|it| {
                                        table.unwrap_named(it.interface_ty) == target_resolved
                                            && it.concrete_ty == ct
                                    })
                                    .map(|it_idx| VmValue::Interface {
                                        concrete_ty: Some(ct),
                                        itable_idx: Some(it_idx),
                                        payload: Some(p),
                                    })
                            }
                        }
                        (Some(ct), Some(p)) if ct == *target_ty => Some(*p),
                        _ => None,
                    };
                    match matched {
                        Some(val) => {
                            stack.push(val);
                            if *checked {
                                stack.push(VmValue::Bool { value: true });
                            }
                        }
                        None => {
                            if *checked {
                                stack.push(zero_value(table, *target_ty));
                                stack.push(VmValue::Bool { value: false });
                            } else {
                                return Err(Diagnostic::runtime_fault(
                                    "E-VM-TYPE-ASSERT",
                                    "interface type assertion failed",
                                    "use comma-ok form `v, ok := x.(T)` or ensure dynamic type matches",
                                    Some(source),
                                ));
                            }
                        }
                    }
                }
                InstructionV2::InterfaceTypeId(_) => {
                    let VmValue::Interface { concrete_ty, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    stack.push(VmValue::Int {
                        width: IntWidth::I64,
                        signed: true,
                        bits: concrete_ty.map_or(0, |t| u64::from(t.0)),
                    });
                }
                InstructionV2::ChanMakeAt { chan_ty, source } => {
                    let cap_i = pop_i64_int(stack.pop().expect("stack"));
                    if cap_i < 0 {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-CHAN-CAP",
                            format!("negative channel buffer capacity {cap_i}"),
                            "use a non-negative channel capacity",
                            Some(source),
                        ));
                    }
                    let TypeKind::Chan { elem, .. } =
                        *table.get(table.unwrap_named(*chan_ty)).expect("chan ty")
                    else {
                        unreachable!()
                    };
                    let esize = table.size_of(elem).unwrap_or(8).max(8) as usize;
                    let cap_usize = usize::try_from(cap_i).unwrap_or(usize::MAX);
                    if cap_usize
                        .checked_mul(esize)
                        .is_none_or(|bytes| bytes > limits.max_memory_bytes)
                    {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-MEMORY-BUDGET",
                            format!(
                                "channel buffer capacity {cap_i} exceeds max_memory_bytes ({})",
                                limits.max_memory_bytes
                            ),
                            "reduce channel buffer capacity or increase max_memory_bytes",
                            Some(source),
                        ));
                    }
                    let cid = (channels.len() as u64) + 1;
                    channels.push(Channel {
                        elem_ty: elem,
                        cap: cap_usize,
                        closed: false,
                        buffer: VecDeque::new(),
                    });
                    stack.push(VmValue::Chan {
                        elem_ty: elem,
                        chan_id: Some(cid),
                    });
                }
                InstructionV2::ChanSendAt { source, .. } => {
                    let val = stack.pop().expect("stack");
                    let VmValue::Chan { chan_id, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let mut blocked = false;
                    if let Some(cid) = chan_id {
                        let ch = &mut channels[(cid - 1) as usize];
                        if ch.closed {
                            return Err(Diagnostic::runtime_fault(
                                "E-VM-SEND-CLOSED-CHAN",
                                "send on closed channel",
                                "do not send to a channel after close(ch)",
                                Some(source),
                            ));
                        }
                        if let Some((rgid, sel_idx)) = find_blocked_receiver(&goroutines, cid) {
                            wake_receiver(&mut goroutines, &mut ready, rgid, sel_idx, val, true);
                        } else if ch.buffer.len() < ch.cap {
                            ch.buffer.push_back(val);
                        } else {
                            blocked = true;
                            let wo = next_wait_order;
                            next_wait_order += 1;
                            goroutines[cur_gid].state = GoroutineState::Blocked {
                                wait: WaitOp::Send {
                                    chan_id: Some(cid),
                                    val,
                                },
                                wait_order: wo,
                                source: source.clone(),
                            };
                        }
                    } else {
                        blocked = true;
                        let wo = next_wait_order;
                        next_wait_order += 1;
                        goroutines[cur_gid].state = GoroutineState::Blocked {
                            wait: WaitOp::Send { chan_id: None, val },
                            wait_order: wo,
                            source: source.clone(),
                        };
                    }
                    if blocked {
                        goroutines[cur_gid].frames = std::mem::take(&mut frames);
                        goroutines[cur_gid].stack = std::mem::take(&mut stack);
                        goroutines[cur_gid].active_panic = active_panic.take();
                        let Some(next_gid) = ready.pop_front() else {
                            return Err(build_deadlock_diag(&goroutines));
                        };
                        cur_gid = next_gid;
                        frames = std::mem::take(&mut goroutines[cur_gid].frames);
                        stack = std::mem::take(&mut goroutines[cur_gid].stack);
                        active_panic = goroutines[cur_gid].active_panic.take();
                        quantum_left = limits.quantum_steps;
                    }
                }
                InstructionV2::ChanRecvAt {
                    checked, source, ..
                } => {
                    let VmValue::Chan { elem_ty, chan_id } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let mut blocked = false;
                    if let Some(cid) = chan_id {
                        if !channels[(cid - 1) as usize].buffer.is_empty() {
                            let val = channels[(cid - 1) as usize].buffer.pop_front().unwrap();
                            // If a sender was waiting on this full buffered channel, move its value in
                            if let Some((sgid, sel_idx)) = find_blocked_sender(&goroutines, cid) {
                                let sval = wake_sender(&mut goroutines, &mut ready, sgid, sel_idx);
                                channels[(cid - 1) as usize].buffer.push_back(sval);
                            }
                            stack.push(val);
                            if *checked {
                                stack.push(VmValue::Bool { value: true });
                            }
                        } else if let Some((sgid, sel_idx)) = find_blocked_sender(&goroutines, cid)
                        {
                            let val = wake_sender(&mut goroutines, &mut ready, sgid, sel_idx);
                            stack.push(val);
                            if *checked {
                                stack.push(VmValue::Bool { value: true });
                            }
                        } else if channels[(cid - 1) as usize].closed {
                            stack.push(zero_value(table, elem_ty));
                            if *checked {
                                stack.push(VmValue::Bool { value: false });
                            }
                        } else {
                            blocked = true;
                            let wo = next_wait_order;
                            next_wait_order += 1;
                            goroutines[cur_gid].state = GoroutineState::Blocked {
                                wait: WaitOp::Recv {
                                    chan_id: Some(cid),
                                    checked: *checked,
                                },
                                wait_order: wo,
                                source: source.clone(),
                            };
                        }
                    } else {
                        blocked = true;
                        let wo = next_wait_order;
                        next_wait_order += 1;
                        goroutines[cur_gid].state = GoroutineState::Blocked {
                            wait: WaitOp::Recv {
                                chan_id: None,
                                checked: *checked,
                            },
                            wait_order: wo,
                            source: source.clone(),
                        };
                    }
                    if blocked {
                        goroutines[cur_gid].frames = std::mem::take(&mut frames);
                        goroutines[cur_gid].stack = std::mem::take(&mut stack);
                        goroutines[cur_gid].active_panic = active_panic.take();
                        let Some(next_gid) = ready.pop_front() else {
                            return Err(build_deadlock_diag(&goroutines));
                        };
                        cur_gid = next_gid;
                        frames = std::mem::take(&mut goroutines[cur_gid].frames);
                        stack = std::mem::take(&mut goroutines[cur_gid].stack);
                        active_panic = goroutines[cur_gid].active_panic.take();
                        quantum_left = limits.quantum_steps;
                    }
                }
                InstructionV2::ChanCloseAt { source, .. } => {
                    let VmValue::Chan { chan_id, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let Some(cid) = chan_id else {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-CLOSE-NIL-CHAN",
                            "close of nil channel",
                            "initialize channel with make(chan T) before closing",
                            Some(source),
                        ));
                    };
                    let ch = &mut channels[(cid - 1) as usize];
                    if ch.closed {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-CLOSE-CLOSED-CHAN",
                            "close of already closed channel",
                            "close each channel at most once",
                            Some(source),
                        ));
                    }
                    ch.closed = true;
                    let elem_ty = ch.elem_ty;
                    // Any sender blocked on this channel traps with E-VM-SEND-CLOSED-CHAN
                    if find_blocked_sender(&goroutines, cid).is_some() {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-SEND-CLOSED-CHAN",
                            "send on closed channel",
                            "do not close a channel while another goroutine is blocked sending to it",
                            Some(source),
                        ));
                    }
                    // Wake all blocked receivers with (zero, false)
                    while let Some((rgid, sel_idx)) = find_blocked_receiver(&goroutines, cid) {
                        let z = zero_value(table, elem_ty);
                        wake_receiver(&mut goroutines, &mut ready, rgid, sel_idx, z, false);
                    }
                }
                InstructionV2::ChanLen(_) => {
                    let VmValue::Chan { chan_id, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let len = chan_id.map_or(0, |cid| channels[(cid - 1) as usize].buffer.len());
                    stack.push(VmValue::Int {
                        width: IntWidth::I64,
                        signed: true,
                        bits: len as u64,
                    });
                }
                InstructionV2::ChanCap(_) => {
                    let VmValue::Chan { chan_id, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let cap = chan_id.map_or(0, |cid| channels[(cid - 1) as usize].cap);
                    stack.push(VmValue::Int {
                        width: IntWidth::I64,
                        signed: true,
                        bits: cap as u64,
                    });
                }
                InstructionV2::SpawnGoroutineDirect { function, source } => {
                    if goroutines.len() >= limits.max_goroutines {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-GOROUTINE-BUDGET",
                            format!(
                                "goroutine count reached max_goroutines ({})",
                                limits.max_goroutines
                            ),
                            "reduce spawned goroutines or increase max_goroutines",
                            Some(source),
                        ));
                    }
                    let argc = program.functions[*function].params.len();
                    let split = stack.len() - argc;
                    let args = stack.split_off(split);
                    let mut child_frame = FrameV2::new(verified, *function);
                    for (slot, arg) in child_frame.locals[..argc].iter_mut().zip(args) {
                        *slot = Some(arg);
                    }
                    let new_gid = goroutines.len();
                    goroutines.push(Goroutine {
                        frames: vec![child_frame],
                        stack: Vec::new(),
                        state: GoroutineState::Runnable,
                        active_panic: None,
                        active_exception: None,
                    });
                    ready.push_back(new_gid);
                }
                InstructionV2::SpawnGoroutineIndirect { func_ty, source } => {
                    if goroutines.len() >= limits.max_goroutines {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-GOROUTINE-BUDGET",
                            format!(
                                "goroutine count reached max_goroutines ({})",
                                limits.max_goroutines
                            ),
                            "reduce spawned goroutines or increase max_goroutines",
                            Some(source),
                        ));
                    }
                    let TypeKind::Func { params, .. } =
                        table.get(table.unwrap_named(*func_ty)).expect("func ty")
                    else {
                        unreachable!()
                    };
                    let argc = params.len();
                    let split = stack.len() - argc;
                    let args = stack.split_off(split);
                    let (function, env) = match stack.pop().expect("stack") {
                        VmValue::FuncPtr { function } => (function, None),
                        VmValue::Closure { function, env } => (function, env),
                        _ => unreachable!(),
                    };
                    let Some(callee) = function else {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-NULL-CALL",
                            "attempted go call through nil function value",
                            "check function value before spawning goroutine",
                            Some(source),
                        ));
                    };
                    let mut child_frame = FrameV2::new(verified, callee);
                    let mut slot_idx = 0;
                    if let Some(handle) = env {
                        child_frame.locals[0] = Some(VmValue::Pointer { handle });
                        slot_idx = 1;
                    }
                    for (slot, arg) in child_frame.locals[slot_idx..slot_idx + argc]
                        .iter_mut()
                        .zip(args)
                    {
                        *slot = Some(arg);
                    }
                    let new_gid = goroutines.len();
                    goroutines.push(Goroutine {
                        frames: vec![child_frame],
                        stack: Vec::new(),
                        state: GoroutineState::Runnable,
                        active_panic: None,
                        active_exception: None,
                    });
                    ready.push_back(new_gid);
                }
                InstructionV2::SelectAt {
                    cases,
                    has_default,
                    site_id,
                    source,
                } => {
                    // Pop operands in reverse order
                    let mut resolved: Vec<ResolvedSelectCase> = Vec::with_capacity(cases.len());
                    for c in cases.iter().rev() {
                        match c {
                            SelectCaseOp::Send { .. } => {
                                let val = stack.pop().expect("stack");
                                let VmValue::Chan { chan_id, .. } = stack.pop().expect("stack")
                                else {
                                    unreachable!()
                                };
                                resolved.push(ResolvedSelectCase::Send { chan_id, val });
                            }
                            SelectCaseOp::Recv {
                                dst_slot, ok_slot, ..
                            } => {
                                let VmValue::Chan { elem_ty, chan_id } =
                                    stack.pop().expect("stack")
                                else {
                                    unreachable!()
                                };
                                resolved.push(ResolvedSelectCase::Recv {
                                    chan_id,
                                    elem_ty,
                                    dst_slot: *dst_slot,
                                    ok_slot: *ok_slot,
                                });
                            }
                        }
                    }
                    resolved.reverse();

                    // Find all currently ready cases
                    let mut ready_cases: Vec<usize> = Vec::new();
                    for (idx, rc) in resolved.iter().enumerate() {
                        match rc {
                            ResolvedSelectCase::Send {
                                chan_id: Some(cid), ..
                            } => {
                                let ch = &channels[(*cid - 1) as usize];
                                if ch.closed
                                    || ch.buffer.len() < ch.cap
                                    || find_blocked_receiver(&goroutines, *cid).is_some()
                                {
                                    ready_cases.push(idx);
                                }
                            }
                            ResolvedSelectCase::Recv {
                                chan_id: Some(cid), ..
                            } => {
                                let ch = &channels[(*cid - 1) as usize];
                                if !ch.buffer.is_empty()
                                    || ch.closed
                                    || find_blocked_sender(&goroutines, *cid).is_some()
                                {
                                    ready_cases.push(idx);
                                }
                            }
                            _ => {}
                        }
                    }

                    if !ready_cases.is_empty() {
                        let pick_idx = if ready_cases.len() == 1 {
                            ready_cases[0]
                        } else {
                            let seed = total_steps
                                ^ (cur_gid as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
                                ^ u64::from(*site_id);
                            let r = splitmix64(seed) as usize;
                            ready_cases[r % ready_cases.len()]
                        };
                        match &resolved[pick_idx] {
                            ResolvedSelectCase::Send {
                                chan_id: Some(cid),
                                val,
                            } => {
                                let cid = *cid;
                                let val = val.clone();
                                if channels[(cid - 1) as usize].closed {
                                    return Err(Diagnostic::runtime_fault(
                                        "E-VM-SEND-CLOSED-CHAN",
                                        "send on closed channel in select",
                                        "do not send to a closed channel",
                                        Some(source),
                                    ));
                                }
                                if let Some((rgid, sel_idx)) =
                                    find_blocked_receiver(&goroutines, cid)
                                {
                                    wake_receiver(
                                        &mut goroutines,
                                        &mut ready,
                                        rgid,
                                        sel_idx,
                                        val,
                                        true,
                                    );
                                } else {
                                    channels[(cid - 1) as usize].buffer.push_back(val);
                                }
                            }
                            ResolvedSelectCase::Recv {
                                chan_id: Some(cid),
                                elem_ty,
                                dst_slot,
                                ok_slot,
                            } => {
                                let cid = *cid;
                                let (val, ok) = if !channels[(cid - 1) as usize].buffer.is_empty() {
                                    let v =
                                        channels[(cid - 1) as usize].buffer.pop_front().unwrap();
                                    if let Some((sgid, sel_idx)) =
                                        find_blocked_sender(&goroutines, cid)
                                    {
                                        let sv =
                                            wake_sender(&mut goroutines, &mut ready, sgid, sel_idx);
                                        channels[(cid - 1) as usize].buffer.push_back(sv);
                                    }
                                    (v, true)
                                } else if let Some((sgid, sel_idx)) =
                                    find_blocked_sender(&goroutines, cid)
                                {
                                    (
                                        wake_sender(&mut goroutines, &mut ready, sgid, sel_idx),
                                        true,
                                    )
                                } else {
                                    (zero_value(table, *elem_ty), false)
                                };
                                if let Some(ds) = *dst_slot {
                                    frame.locals[ds] = Some(val);
                                }
                                if let Some(os) = *ok_slot {
                                    frame.locals[os] = Some(VmValue::Bool { value: ok });
                                }
                            }
                            _ => unreachable!(),
                        }
                        stack.push(VmValue::Int {
                            width: IntWidth::I64,
                            signed: true,
                            bits: pick_idx as u64,
                        });
                    } else if *has_default {
                        stack.push(VmValue::Int {
                            width: IntWidth::I64,
                            signed: true,
                            bits: resolved.len() as u64,
                        });
                    } else {
                        let wo = next_wait_order;
                        next_wait_order += 1;
                        goroutines[cur_gid].state = GoroutineState::Blocked {
                            wait: WaitOp::Select { cases: resolved },
                            wait_order: wo,
                            source: source.clone(),
                        };
                        goroutines[cur_gid].frames = std::mem::take(&mut frames);
                        goroutines[cur_gid].stack = std::mem::take(&mut stack);
                        goroutines[cur_gid].active_panic = active_panic.take();
                        let Some(next_gid) = ready.pop_front() else {
                            return Err(build_deadlock_diag(&goroutines));
                        };
                        cur_gid = next_gid;
                        frames = std::mem::take(&mut goroutines[cur_gid].frames);
                        stack = std::mem::take(&mut goroutines[cur_gid].stack);
                        active_panic = goroutines[cur_gid].active_panic.take();
                        quantum_left = limits.quantum_steps;
                    }
                }
                InstructionV2::BuiltinAt { op, source, .. } => match op {
                    StdlibBuiltinOp::WriteStdoutByte => {
                        let b = pop_i64_int(stack.pop().expect("stack")) as u8;
                        if stdout_buf.len() + 1 > limits.max_output_bytes {
                            return Err(Diagnostic::runtime_fault(
                                "E-VM-OUTPUT-BUDGET",
                                "stdout buffer exceeded max_output_bytes",
                                "reduce output volume or increase max_output_bytes",
                                Some(source),
                            ));
                        }
                        stdout_buf.push(b);
                        stack.push(VmValue::Int {
                            width: IntWidth::I32,
                            signed: true,
                            bits: u64::from(b),
                        });
                    }
                    StdlibBuiltinOp::WriteStdoutStr => {
                        let VmValue::String { bytes } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        if stdout_buf.len().saturating_add(bytes.len()) > limits.max_output_bytes {
                            return Err(Diagnostic::runtime_fault(
                                "E-VM-OUTPUT-BUDGET",
                                "stdout buffer exceeded max_output_bytes",
                                "reduce output volume or increase max_output_bytes",
                                Some(source),
                            ));
                        }
                        let n = bytes.len() as u64;
                        stdout_buf.extend_from_slice(&bytes);
                        stack.push(VmValue::Int {
                            width: IntWidth::I64,
                            signed: true,
                            bits: n,
                        });
                    }
                    StdlibBuiltinOp::WriteStderrStr => {
                        let VmValue::String { bytes } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        if stderr_buf.len().saturating_add(bytes.len()) > limits.max_output_bytes {
                            return Err(Diagnostic::runtime_fault(
                                "E-VM-OUTPUT-BUDGET",
                                "stderr buffer exceeded max_output_bytes",
                                "reduce output volume or increase max_output_bytes",
                                Some(source),
                            ));
                        }
                        let n = bytes.len() as u64;
                        stderr_buf.extend_from_slice(&bytes);
                        stack.push(VmValue::Int {
                            width: IntWidth::I64,
                            signed: true,
                            bits: n,
                        });
                    }
                    StdlibBuiltinOp::AllocBytes => {
                        let sz = pop_i64_int(stack.pop().expect("stack"));
                        let handle = if sz <= 0 {
                            mem.alloc(1, 8, AllocKind::Heap, false, source)?
                        } else {
                            mem.alloc(sz as usize, 8, AllocKind::Heap, false, source)?
                        };
                        stack.push(VmValue::Pointer { handle });
                    }
                    StdlibBuiltinOp::ReallocBytes => {
                        let new_sz = pop_i64_int(stack.pop().expect("stack")).max(1) as usize;
                        let VmValue::Pointer { handle: old } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        let new_h = mem.alloc(new_sz, 8, AllocKind::Heap, false, source)?;
                        if !old.is_null() {
                            let old_sz = mem.check_live(old, source)?.size;
                            let copy_len = old_sz.min(new_sz);
                            if copy_len > 0 {
                                mem.copy_within_or_between(new_h, old, copy_len, source)?;
                            }
                            mem.free(old, source)?;
                        }
                        stack.push(VmValue::Pointer { handle: new_h });
                    }
                    StdlibBuiltinOp::FreeBytes => {
                        let VmValue::Pointer { handle } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        mem.free(handle, source)?;
                    }
                    StdlibBuiltinOp::MemCopy => {
                        let n = pop_i64_int(stack.pop().expect("stack"));
                        let VmValue::Pointer { handle: src } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        let VmValue::Pointer { handle: dst } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        if n > 0 {
                            mem.copy_within_or_between(dst, src, n as usize, source)?;
                        }
                        stack.push(VmValue::Pointer { handle: dst });
                    }
                    StdlibBuiltinOp::MathSqrt
                    | StdlibBuiltinOp::MathFloor
                    | StdlibBuiltinOp::MathCeil
                    | StdlibBuiltinOp::MathFabs
                    | StdlibBuiltinOp::MathSin
                    | StdlibBuiltinOp::MathCos
                    | StdlibBuiltinOp::MathLog
                    | StdlibBuiltinOp::MathExp
                    | StdlibBuiltinOp::MathTan
                    | StdlibBuiltinOp::MathRound
                    | StdlibBuiltinOp::MathTrunc => {
                        let VmValue::Float64 { bits } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        let x = f64::from_bits(bits);
                        let y = match op {
                            StdlibBuiltinOp::MathSqrt => x.sqrt(),
                            StdlibBuiltinOp::MathFloor => x.floor(),
                            StdlibBuiltinOp::MathCeil => x.ceil(),
                            StdlibBuiltinOp::MathFabs => x.abs(),
                            StdlibBuiltinOp::MathSin => x.sin(),
                            StdlibBuiltinOp::MathCos => x.cos(),
                            StdlibBuiltinOp::MathLog => x.ln(),
                            StdlibBuiltinOp::MathExp => x.exp(),
                            StdlibBuiltinOp::MathTan => x.tan(),
                            StdlibBuiltinOp::MathRound => x.round(),
                            StdlibBuiltinOp::MathTrunc => x.trunc(),
                            _ => unreachable!(),
                        };
                        stack.push(VmValue::Float64 {
                            bits: canonicalize_f64(y),
                        });
                    }
                    StdlibBuiltinOp::MathPow
                    | StdlibBuiltinOp::MathFmod
                    | StdlibBuiltinOp::MathAtan2 => {
                        let VmValue::Float64 { bits: rb } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        let VmValue::Float64 { bits: lb } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        let (a, b) = (f64::from_bits(lb), f64::from_bits(rb));
                        let y = match op {
                            StdlibBuiltinOp::MathPow => a.powf(b),
                            StdlibBuiltinOp::MathFmod => a % b,
                            StdlibBuiltinOp::MathAtan2 => a.atan2(b),
                            _ => unreachable!(),
                        };
                        stack.push(VmValue::Float64 {
                            bits: canonicalize_f64(y),
                        });
                    }
                    StdlibBuiltinOp::FormatI64 => {
                        let v = pop_i64_int(stack.pop().expect("stack"));
                        stack.push(VmValue::String {
                            bytes: v.to_string().into_bytes(),
                        });
                    }
                    StdlibBuiltinOp::FormatU64 => {
                        let VmValue::Int { bits, .. } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        stack.push(VmValue::String {
                            bytes: bits.to_string().into_bytes(),
                        });
                    }
                    StdlibBuiltinOp::FormatF64 => {
                        let VmValue::Float64 { bits } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        let x = f64::from_bits(bits);
                        let s = if x.is_nan() {
                            "NaN".to_owned()
                        } else if x.is_infinite() {
                            if x.is_sign_positive() {
                                "+Inf".to_owned()
                            } else {
                                "-Inf".to_owned()
                            }
                        } else {
                            format!("{x}")
                        };
                        stack.push(VmValue::String {
                            bytes: s.into_bytes(),
                        });
                    }
                    StdlibBuiltinOp::FormatF64Prec => {
                        let prec = pop_i64_int(stack.pop().expect("stack")).clamp(0, 32) as usize;
                        let VmValue::Float64 { bits } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        let x = f64::from_bits(bits);
                        let s = if x.is_nan() {
                            "nan".to_owned()
                        } else if x.is_infinite() {
                            if x.is_sign_positive() {
                                "inf".to_owned()
                            } else {
                                "-inf".to_owned()
                            }
                        } else {
                            format!("{x:.prec$}")
                        };
                        stack.push(VmValue::String {
                            bytes: s.into_bytes(),
                        });
                    }
                    StdlibBuiltinOp::ParseI64 => {
                        let VmValue::String { bytes } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        match std::str::from_utf8(&bytes)
                            .ok()
                            .and_then(|s| s.trim().parse::<i64>().ok())
                        {
                            Some(v) => {
                                stack.push(VmValue::Int {
                                    width: IntWidth::I64,
                                    signed: true,
                                    bits: v as u64,
                                });
                                stack.push(VmValue::Bool { value: true });
                            }
                            None => {
                                stack.push(VmValue::Int {
                                    width: IntWidth::I64,
                                    signed: true,
                                    bits: 0,
                                });
                                stack.push(VmValue::Bool { value: false });
                            }
                        }
                    }
                    StdlibBuiltinOp::ParseF64 => {
                        let VmValue::String { bytes } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        match std::str::from_utf8(&bytes)
                            .ok()
                            .and_then(|s| s.trim().parse::<f64>().ok())
                        {
                            Some(v) => {
                                stack.push(VmValue::Float64 {
                                    bits: canonicalize_f64(v),
                                });
                                stack.push(VmValue::Bool { value: true });
                            }
                            None => {
                                stack.push(VmValue::Float64 { bits: 0 });
                                stack.push(VmValue::Bool { value: false });
                            }
                        }
                    }
                    StdlibBuiltinOp::Utf8CharLen => {
                        let VmValue::String { bytes } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        let count = String::from_utf8_lossy(&bytes).chars().count() as i64;
                        stack.push(VmValue::Int {
                            width: IntWidth::I64,
                            signed: true,
                            bits: count as u64,
                        });
                    }
                    StdlibBuiltinOp::Utf8DecodeChar => {
                        let offset = pop_i64_int(stack.pop().expect("stack"));
                        let VmValue::String { bytes } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        if offset < 0 || (offset as usize) >= bytes.len() {
                            stack.push(VmValue::Int {
                                width: IntWidth::I32,
                                signed: false,
                                bits: 0,
                            });
                            stack.push(VmValue::Int {
                                width: IntWidth::I64,
                                signed: true,
                                bits: 0,
                            });
                        } else {
                            let slice = &bytes[offset as usize..];
                            let s = String::from_utf8_lossy(slice);
                            let ch = s.chars().next().unwrap_or('\u{FFFD}');
                            let width =
                                if std::str::from_utf8(&slice[..ch.len_utf8().min(slice.len())])
                                    .is_ok()
                                {
                                    ch.len_utf8() as i64
                                } else {
                                    1
                                };
                            stack.push(VmValue::Int {
                                width: IntWidth::I32,
                                signed: false,
                                bits: u64::from(ch as u32),
                            });
                            stack.push(VmValue::Int {
                                width: IntWidth::I64,
                                signed: true,
                                bits: width as u64,
                            });
                        }
                    }
                    StdlibBuiltinOp::Utf8EncodeChar => {
                        let VmValue::Int { bits, .. } = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        let ch = char::from_u32(bits as u32).unwrap_or('\u{FFFD}');
                        let mut buf = [0_u8; 4];
                        let s = ch.encode_utf8(&mut buf);
                        stack.push(VmValue::String {
                            bytes: s.as_bytes().to_vec(),
                        });
                    }
                },
                InstructionV2::DeferPush { recover_block, .. } => {
                    let thunk = stack.pop().expect("stack");
                    let cur = frames.last_mut().expect("active frame");
                    cur.defers.push(thunk);
                    if let Some(rb) = recover_block {
                        cur.recover_block = Some(*rb);
                    }
                }
                InstructionV2::DeferRun { source } => {
                    let next_thunk = frames.last_mut().expect("active frame").defers.pop();
                    if let Some(thunk) = next_thunk {
                        // Re-execute DeferRun when this deferred thunk returns so all defers run in LIFO order.
                        frames.last_mut().expect("active frame").instruction -= 1;
                        push_defer_thunk_frame(
                            verified,
                            &mut frames,
                            &stack,
                            thunk,
                            limits.max_frames,
                            source,
                        )?;
                    }
                }
                InstructionV2::PanicAt { source, .. } => {
                    let val = stack.pop().expect("stack");
                    active_panic = Some((val, source.clone()));
                    let cur = frames.last_mut().expect("active frame");
                    cur.unwinding = true;
                    stack.truncate(cur.stack_base);
                    if let Some(err) = step_unwind_frames(
                        verified,
                        &mut frames,
                        &mut stack,
                        &mut mem,
                        &mut active_panic,
                        limits.max_frames,
                    ) {
                        return Err(err);
                    }
                    if frames.is_empty() {
                        if cur_gid == 0 {
                            return Ok(VmExecResult {
                                values: Vec::new(),
                                stdout: stdout_buf,
                                stderr: stderr_buf,
                            });
                        }
                        goroutines[cur_gid].state = GoroutineState::Finished;
                        let Some(next_gid) = ready.pop_front() else {
                            return Err(build_deadlock_diag(&goroutines));
                        };
                        cur_gid = next_gid;
                        frames = std::mem::take(&mut goroutines[cur_gid].frames);
                        stack = std::mem::take(&mut goroutines[cur_gid].stack);
                        active_panic = goroutines[cur_gid].active_panic.take();
                        quantum_left = limits.quantum_steps;
                    }
                }
                InstructionV2::Recover { .. } => {
                    let is_defer = frames.last().is_some_and(|f| f.is_defer_frame);
                    if is_defer {
                        if let Some((val, _)) = active_panic.take() {
                            stack.push(val);
                        } else {
                            stack.push(VmValue::Interface {
                                concrete_ty: None,
                                itable_idx: None,
                                payload: None,
                            });
                        }
                    } else {
                        stack.push(VmValue::Interface {
                            concrete_ty: None,
                            itable_idx: None,
                            payload: None,
                        });
                    }
                }
                InstructionV2::SliceFromArrayPtr {
                    slice_ty,
                    array_ptr_ty,
                } => {
                    let VmValue::Pointer { handle } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let TypeKind::Slice { elem } =
                        *table.get(table.unwrap_named(*slice_ty)).expect("slice")
                    else {
                        unreachable!()
                    };
                    let TypeKind::Pointer { target, .. } =
                        *table.get(table.unwrap_named(*array_ptr_ty)).expect("ptr")
                    else {
                        unreachable!()
                    };
                    let TypeKind::Array { len, .. } =
                        *table.get(table.unwrap_named(target)).expect("array")
                    else {
                        unreachable!()
                    };
                    stack.push(VmValue::Slice {
                        elem_ty: elem,
                        data: handle,
                        len: len as usize,
                        cap: len as usize,
                    });
                }
                InstructionV2::MakeTaggedEnum { ty, variant_idx } => {
                    let resolved = table.unwrap_named(*ty);
                    let TypeKind::TaggedEnum { variants, .. } =
                        table.get(resolved).expect("verified tagged enum")
                    else {
                        unreachable!()
                    };
                    let variant = &variants[*variant_idx];
                    let mut fields = vec![VmValue::Bool { value: false }; variant.payload.len()];
                    for slot in fields.iter_mut().rev() {
                        *slot = stack.pop().expect("stack");
                    }
                    stack.push(VmValue::TaggedEnum {
                        ty: resolved,
                        tag: variant.tag,
                        variant_idx: *variant_idx,
                        fields,
                    });
                }
                InstructionV2::TaggedEnumTag { .. } => {
                    let VmValue::TaggedEnum { tag, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    stack.push(VmValue::Int {
                        width: IntWidth::I32,
                        signed: false,
                        bits: u64::from(tag),
                    });
                }
                InstructionV2::TaggedEnumPayloadAt {
                    variant_idx,
                    field_idx,
                    source,
                    ..
                } => {
                    let VmValue::TaggedEnum {
                        variant_idx: actual_idx,
                        fields,
                        ..
                    } = stack.pop().expect("stack")
                    else {
                        unreachable!()
                    };
                    if actual_idx != *variant_idx {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-ENUM-TAG",
                            format!(
                                "tagged enum variant mismatch: expected variant #{variant_idx}, found #{actual_idx}"
                            ),
                            "check the active enum tag before extracting its payload",
                            Some(source),
                        ));
                    }
                    stack.push(fields[*field_idx].clone());
                }
                InstructionV2::DynBox { .. } => {
                    let val = stack.pop().expect("stack");
                    stack.push(VmValue::Dyn(box_vm_value(val)));
                }
                InstructionV2::DynUnboxAt { to_ty, source } => {
                    let VmValue::Dyn(d) = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    stack.push(unbox_dyn_value(table, *to_ty, d, source)?);
                }
                InstructionV2::DynConst { lit } => {
                    stack.push(VmValue::Dyn(eval_dyn_const(lit)));
                }
                InstructionV2::DynUnaryAt { op, source } => {
                    let VmValue::Dyn(d) = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    stack.push(dyn_arena.eval_unary(*op, d, source)?);
                }
                InstructionV2::DynBinaryAt { op, source } => {
                    let VmValue::Dyn(rhs) = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let VmValue::Dyn(lhs) = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    stack.push(dyn_arena.eval_binary(*op, lhs, rhs, source)?);
                }
                InstructionV2::DynContainerAt { op, arity, source } => {
                    if *op == DynContainerOp::CallDyn {
                        let mut call_args = vec![DynVal::Null; *arity];
                        for slot in call_args.iter_mut().rev() {
                            let VmValue::Dyn(d) = stack.pop().expect("stack") else {
                                unreachable!()
                            };
                            *slot = d;
                        }
                        let VmValue::Dyn(callee) = stack.pop().expect("stack") else {
                            unreachable!()
                        };
                        let DynVal::Func { function, env } = callee else {
                            return Err(Diagnostic::runtime_fault(
                                "E-VM-DYN-TYPE",
                                "object is not callable",
                                "only functions or closures can be invoked via CallDyn",
                                Some(source),
                            ));
                        };
                        let callee_fn = program.functions.get(function).ok_or_else(|| {
                            Diagnostic::runtime_fault(
                                "E-VM-DYN-TYPE",
                                "invalid dynamic function index",
                                "rebuild with valid IR v2",
                                Some(source),
                            )
                        })?;
                        let env_offset = usize::from(env.is_some());
                        if callee_fn.params.len() != call_args.len() + env_offset
                            || callee_fn.results.len() != 1
                        {
                            return Err(Diagnostic::runtime_fault(
                                "E-VM-DYN-TYPE",
                                format!(
                                    "dynamic call arity mismatch: expected {} args, got {}",
                                    callee_fn.params.len().saturating_sub(env_offset),
                                    call_args.len()
                                ),
                                "pass the exact number of arguments expected by the callable",
                                Some(source),
                            ));
                        }
                        if frames.len() >= limits.max_frames {
                            return Err(Diagnostic::project_config(
                                "E-VM-FRAME-BUDGET",
                                "execution call depth budget is exhausted",
                                "increase max_frames or inspect recursive calls",
                            ));
                        }
                        let mut called = FrameV2::new(verified, function);
                        if let Some(handle) = env {
                            called.locals[0] = Some(VmValue::Pointer { handle });
                        }
                        for (i, arg) in call_args.into_iter().enumerate() {
                            called.locals[env_offset + i] = Some(VmValue::Dyn(arg));
                        }
                        called.stack_base = stack.len();
                        frames.push(called);
                    } else {
                        let pop_count = match op {
                            DynContainerOp::MakeTuple
                            | DynContainerOp::MakeList
                            | DynContainerOp::MakeSet => *arity,
                            DynContainerOp::MakeDict => *arity * 2,
                            DynContainerOp::MakeObject { .. } => 0,
                            DynContainerOp::ListPush
                            | DynContainerOp::ListExtend
                            | DynContainerOp::ListRemove
                            | DynContainerOp::DelItem
                            | DynContainerOp::DictUpdate
                            | DynContainerOp::SetAdd
                            | DynContainerOp::SetDiscard
                            | DynContainerOp::ObjDelAttr
                            | DynContainerOp::SetUnion
                            | DynContainerOp::SetInter
                            | DynContainerOp::SetDiff
                            | DynContainerOp::ObjGetAttr
                            | DynContainerOp::ObjHasAttr => 2,
                            DynContainerOp::ListPop
                            | DynContainerOp::DictKeys
                            | DynContainerOp::DictValues
                            | DynContainerOp::DictItems
                            | DynContainerOp::ObjAttrsDict
                            | DynContainerOp::ListReverse
                            | DynContainerOp::ListSort
                            | DynContainerOp::ObjClassId => 1,
                            DynContainerOp::ListInsert
                            | DynContainerOp::SetItem
                            | DynContainerOp::ObjSetAttr
                            | DynContainerOp::DictGetDefault
                            | DynContainerOp::DictPop => 3,
                            DynContainerOp::SliceGet => 4,
                            DynContainerOp::SliceSet => 5,
                            DynContainerOp::CallDyn => unreachable!(),
                        };
                        let mut args = vec![DynVal::Null; pop_count];
                        for slot in args.iter_mut().rev() {
                            let VmValue::Dyn(d) = stack.pop().expect("stack") else {
                                unreachable!()
                            };
                            *slot = d;
                        }
                        if let Some(res) = dyn_arena.eval_container_non_call(*op, args, source)? {
                            stack.push(res);
                        }
                    }
                }
                InstructionV2::CleanupPush { .. } => {
                    let thunk = stack.pop().expect("stack");
                    let cur = frames.last_mut().expect("active frame");
                    let sd = cur.scope_depth;
                    cur.cleanups.push((sd, thunk));
                }
                InstructionV2::TryPush {
                    catch_block,
                    exc_ty,
                } => {
                    let cur = frames.last_mut().expect("active frame");
                    let sd = cur.scope_depth;
                    cur.try_handlers.push(TryHandler {
                        catch_block: *catch_block,
                        exc_ty: *exc_ty,
                        scope_depth: sd,
                        stack_height: stack.len(),
                    });
                }
                InstructionV2::TryPop => {
                    let cur = frames.last_mut().expect("active frame");
                    if cur.try_handlers.pop().is_none() {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-TRY-UNDERFLOW",
                            "TryPop executed with no active exception handler",
                            "pair every TryPush with a matching TryPop",
                            None,
                        ));
                    }
                }
                InstructionV2::ThrowAt { exc_ty, source } => {
                    let val = stack.pop().expect("stack");
                    if frames.iter().any(|f| f.is_unwind_cleanup_frame) {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-DOUBLE-THROW",
                            "exception thrown while unwinding a scope cleanup/destructor",
                            "avoid throwing uncaught exceptions from destructors or Drop::drop",
                            Some(source),
                        ));
                    }
                    active_exception = Some((*exc_ty, val, source.clone()));
                    let cur = frames.last_mut().expect("active frame");
                    cur.exc_unwinding = true;
                    cur.pending_return = None;
                    stack.truncate(cur.stack_base);
                    if let Some(err) = step_exc_unwind_frames(
                        verified,
                        &mut frames,
                        &mut stack,
                        &mut mem,
                        &mut active_exception,
                        limits.max_frames,
                    ) {
                        return Err(err);
                    }
                }
                InstructionV2::CatchValue { exc_ty } => {
                    let cur = frames.last().expect("active frame");
                    let Some((caught_ty, val, span)) = &cur.caught_exception else {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-EXCEPTION-TYPE",
                            "CatchValue executed with no active caught exception",
                            "only execute CatchValue inside a catch handler before ClearException",
                            None,
                        ));
                    };
                    if *caught_ty != *exc_ty {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-EXCEPTION-TYPE",
                            "caught exception type does not match CatchValue TypeId",
                            "match the exception payload type in TryPush and CatchValue",
                            Some(span),
                        ));
                    }
                    stack.push(val.clone());
                }
                InstructionV2::RethrowAt { source } => {
                    if frames.iter().any(|f| f.is_unwind_cleanup_frame) {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-DOUBLE-THROW",
                            "exception rethrown while unwinding a scope cleanup/destructor",
                            "avoid rethrowing from destructors during stack unwinding",
                            Some(source),
                        ));
                    }
                    let cur = frames.last_mut().expect("active frame");
                    let Some((exc_ty, val, orig_span)) = cur.caught_exception.take() else {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-EXCEPTION-TYPE",
                            "RethrowAt executed with no active caught exception",
                            "only execute bare rethrow inside an active catch handler",
                            Some(source),
                        ));
                    };
                    active_exception = Some((exc_ty, val, orig_span));
                    cur.exc_unwinding = true;
                    cur.pending_return = None;
                    stack.truncate(cur.stack_base);
                    if let Some(err) = step_exc_unwind_frames(
                        verified,
                        &mut frames,
                        &mut stack,
                        &mut mem,
                        &mut active_exception,
                        limits.max_frames,
                    ) {
                        return Err(err);
                    }
                }
                InstructionV2::ClearException => {
                    frames.last_mut().expect("active frame").caught_exception = None;
                }
                InstructionV2::RcNewAt {
                    rc_ty,
                    mutable,
                    source,
                } => {
                    let TypeKind::Rc { elem } =
                        *table.get(table.unwrap_named(*rc_ty)).expect("verified rc")
                    else {
                        unreachable!()
                    };
                    let val = stack.pop().expect("stack");
                    let sz = table.size_of(elem).unwrap_or(8).max(1) as usize;
                    let al = table.align_of(elem).unwrap_or(8).max(1) as usize;
                    let storage = mem.alloc(sz, al, AllocKind::RcBacking, false, source)?;
                    store_value_to_mem(table, &mut mem, storage, elem, &val, source)?;
                    if !*mutable {
                        mem.mark_readonly(storage);
                    }
                    let rc_id = (dyn_arena.rc_cells.len() as u64) + 1;
                    dyn_arena.rc_cells.push(RcCell {
                        elem_ty: elem,
                        strong: 1,
                        storage,
                        mutable: *mutable,
                    });
                    stack.push(VmValue::Rc {
                        elem_ty: elem,
                        rc_id: Some(rc_id),
                    });
                }
                InstructionV2::RcClone { .. } => {
                    let VmValue::Rc { elem_ty, rc_id } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    if let Some(id) = rc_id {
                        let cell = dyn_arena
                            .rc_cells
                            .get_mut((id - 1) as usize)
                            .expect("rc cell");
                        if cell.strong == 0 {
                            return Err(Diagnostic::runtime_fault(
                                "E-VM-DANGLING-PTR",
                                "attempted to clone a dropped Rc handle",
                                "do not clone Rc after its strong count reached 0",
                                None,
                            ));
                        }
                        cell.strong += 1;
                    }
                    stack.push(VmValue::Rc { elem_ty, rc_id });
                }
                InstructionV2::RcDropAt { source, .. } => {
                    let VmValue::Rc { rc_id, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    if let Some(id) = rc_id {
                        let cell =
                            dyn_arena
                                .rc_cells
                                .get_mut((id - 1) as usize)
                                .ok_or_else(|| {
                                    Diagnostic::runtime_fault(
                                        "E-VM-DOUBLE-FREE",
                                        "invalid Rc handle on drop",
                                        "drop each Rc handle at most once",
                                        Some(source),
                                    )
                                })?;
                        if cell.strong == 0 {
                            return Err(Diagnostic::runtime_fault(
                                "E-VM-DOUBLE-FREE",
                                "double drop of Rc handle whose strong count is already 0",
                                "drop each Rc handle at most once",
                                Some(source),
                            ));
                        }
                        cell.strong -= 1;
                        if cell.strong == 0 {
                            mem.release_alloc(cell.storage.alloc_id);
                        }
                    }
                }
                InstructionV2::RcDerefAt { source, .. } => {
                    let VmValue::Rc { rc_id, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let Some(id) = rc_id else {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-NULL-DEREF",
                            "dereferenced null/empty Rc/shared_ptr handle",
                            "check shared_ptr for null before dereferencing",
                            Some(source),
                        ));
                    };
                    let cell = dyn_arena.rc_cells.get((id - 1) as usize).ok_or_else(|| {
                        Diagnostic::runtime_fault(
                            "E-VM-DANGLING-PTR",
                            "unknown Rc handle",
                            "ensure Rc is alive before dereferencing",
                            Some(source),
                        )
                    })?;
                    if cell.strong == 0 {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-DANGLING-PTR",
                            "dereferenced dropped Rc handle",
                            "ensure Rc strong count > 0 before dereferencing",
                            Some(source),
                        ));
                    }
                    let val = load_value_from_mem(table, &mem, cell.storage, cell.elem_ty, source)?;
                    stack.push(val);
                }
                InstructionV2::RcAsPtrAt { source, .. } => {
                    let VmValue::Rc { rc_id, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let Some(id) = rc_id else {
                        stack.push(VmValue::Pointer {
                            handle: PtrHandle::null(),
                        });
                        continue;
                    };
                    let cell = dyn_arena.rc_cells.get((id - 1) as usize).ok_or_else(|| {
                        Diagnostic::runtime_fault(
                            "E-VM-DANGLING-PTR",
                            "unknown Rc handle",
                            "ensure Rc is alive",
                            Some(source),
                        )
                    })?;
                    if cell.strong == 0 {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-DANGLING-PTR",
                            "cannot take pointer from dropped Rc handle",
                            "ensure Rc strong count > 0",
                            Some(source),
                        ));
                    }
                    stack.push(VmValue::Pointer {
                        handle: cell.storage,
                    });
                }
                InstructionV2::RcStrongCount { .. } => {
                    let VmValue::Rc { rc_id, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let count = rc_id
                        .and_then(|id| dyn_arena.rc_cells.get((id - 1) as usize))
                        .map_or(0, |c| c.strong as u64);
                    stack.push(VmValue::Int {
                        width: IntWidth::I64,
                        signed: false,
                        bits: count,
                    });
                }
                InstructionV2::RefCellNewAt { cell_ty, source } => {
                    let TypeKind::RefCell { elem } =
                        *table.get(table.unwrap_named(*cell_ty)).expect("refcell")
                    else {
                        unreachable!()
                    };
                    let val = stack.pop().expect("stack");
                    let sz = table.size_of(elem).unwrap_or(8).max(1) as usize;
                    let al = table.align_of(elem).unwrap_or(8).max(1) as usize;
                    let storage = mem.alloc(sz, al, AllocKind::RefCellBacking, false, source)?;
                    store_value_to_mem(table, &mut mem, storage, elem, &val, source)?;
                    let cell_id = (dyn_arena.ref_cells.len() as u64) + 1;
                    dyn_arena.ref_cells.push(RefCellState {
                        elem_ty: elem,
                        storage,
                        borrow_state: 0,
                    });
                    stack.push(VmValue::RefCell {
                        elem_ty: elem,
                        cell_id: Some(cell_id),
                    });
                }
                InstructionV2::RefCellBorrowAt {
                    mutable, source, ..
                } => {
                    let VmValue::RefCell { cell_id, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let Some(id) = cell_id else {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-REFCELL-BORROW",
                            "attempted to borrow an uninitialized RefCell handle",
                            "construct RefCell via RefCell::new before borrowing",
                            Some(source),
                        ));
                    };
                    let cell = dyn_arena
                        .ref_cells
                        .get_mut((id - 1) as usize)
                        .expect("refcell state");
                    if *mutable {
                        if cell.borrow_state != 0 {
                            return Err(Diagnostic::runtime_fault(
                                "E-VM-REFCELL-BORROW",
                                "RefCell already borrowed when requesting mutable borrow",
                                "drop existing Ref/RefMut guards before calling borrow_mut()",
                                Some(source),
                            ));
                        }
                        cell.borrow_state = -1;
                    } else {
                        if cell.borrow_state < 0 {
                            return Err(Diagnostic::runtime_fault(
                                "E-VM-REFCELL-BORROW",
                                "RefCell already mutably borrowed when requesting shared borrow",
                                "drop existing RefMut guard before calling borrow()",
                                Some(source),
                            ));
                        }
                        cell.borrow_state += 1;
                    }
                    stack.push(VmValue::Pointer {
                        handle: cell.storage,
                    });
                }
                InstructionV2::RefCellReleaseAt {
                    mutable, source, ..
                } => {
                    let VmValue::RefCell { cell_id, .. } = stack.pop().expect("stack") else {
                        unreachable!()
                    };
                    let Some(id) = cell_id else {
                        return Err(Diagnostic::runtime_fault(
                            "E-VM-REFCELL-BORROW",
                            "cannot release uninitialized RefCell handle",
                            "release only valid Ref/RefMut borrows",
                            Some(source),
                        ));
                    };
                    let cell = dyn_arena
                        .ref_cells
                        .get_mut((id - 1) as usize)
                        .expect("refcell state");
                    if *mutable {
                        if cell.borrow_state != -1 {
                            return Err(Diagnostic::runtime_fault(
                                "E-VM-REFCELL-BORROW",
                                "mismatched mutable RefCell borrow release",
                                "match every borrow_mut() with a single mutable release",
                                Some(source),
                            ));
                        }
                        cell.borrow_state = 0;
                    } else {
                        if cell.borrow_state <= 0 {
                            return Err(Diagnostic::runtime_fault(
                                "E-VM-REFCELL-BORROW",
                                "mismatched shared RefCell borrow release",
                                "match every borrow() with a single shared release",
                                Some(source),
                            ));
                        }
                        cell.borrow_state -= 1;
                    }
                }
                InstructionV2::Drop => {
                    stack.pop().expect("stack");
                }
            }
            continue;
        }

        match block.terminator {
            TerminatorV2::Jump { target } => frame.jump(target),
            TerminatorV2::Branch { if_true, if_false } => {
                let VmValue::Bool { value } = stack.pop().expect("stack") else {
                    unreachable!()
                };
                frame.jump(if value { if_true } else { if_false });
            }
            TerminatorV2::Return { count } => {
                // Drain remaining scope RAII cleanups in strict LIFO order before popping frame!
                if !frame.cleanups.is_empty() {
                    if frame.pending_return.is_none() {
                        let split = stack.len().saturating_sub(count);
                        frame.pending_return = Some(stack.split_off(split));
                    }
                    let (_, thunk) = frame.cleanups.pop().expect("cleanup");
                    let dummy = SourceSpan {
                        file: String::new(),
                        start: 0,
                        end: 0,
                    };
                    push_cleanup_frame(
                        verified,
                        &mut frames,
                        &stack,
                        thunk,
                        limits.max_frames,
                        false,
                        &dummy,
                    )?;
                    continue;
                }
                let stashed = frame.pending_return.take();
                mem.release_frame(frame_depth);
                frames.pop();
                if let Some(vals) = stashed {
                    stack.extend(vals);
                }
                if frames.last().is_some_and(|f| f.exc_unwinding) {
                    if let Some(err) = step_exc_unwind_frames(
                        verified,
                        &mut frames,
                        &mut stack,
                        &mut mem,
                        &mut active_exception,
                        limits.max_frames,
                    ) {
                        return Err(err);
                    }
                }
                if frames.last().is_some_and(|f| f.unwinding) {
                    if let Some(err) = step_unwind_frames(
                        verified,
                        &mut frames,
                        &mut stack,
                        &mut mem,
                        &mut active_panic,
                        limits.max_frames,
                    ) {
                        return Err(err);
                    }
                }
                if frames.is_empty() {
                    let split = stack.len().saturating_sub(count);
                    let ret_vals = stack.split_off(split);
                    if cur_gid == 0 {
                        return Ok(VmExecResult {
                            values: ret_vals,
                            stdout: stdout_buf,
                            stderr: stderr_buf,
                        });
                    }
                    goroutines[cur_gid].state = GoroutineState::Finished;
                    let Some(next_gid) = ready.pop_front() else {
                        return Err(build_deadlock_diag(&goroutines));
                    };
                    cur_gid = next_gid;
                    frames = std::mem::take(&mut goroutines[cur_gid].frames);
                    stack = std::mem::take(&mut goroutines[cur_gid].stack);
                    active_panic = goroutines[cur_gid].active_panic.take();
                    active_exception = goroutines[cur_gid].active_exception.take();
                    quantum_left = limits.quantum_steps;
                }
            }
        }
    }
}

fn push_cleanup_frame(
    verified: &VerifiedIrV2,
    frames: &mut Vec<FrameV2>,
    stack: &[VmValue],
    thunk: VmValue,
    max_frames: usize,
    is_unwind: bool,
    source: &SourceSpan,
) -> DiagnosticResult<()> {
    let (function, env) = match thunk {
        VmValue::FuncPtr { function } => (function, None),
        VmValue::Closure { function, env } => (function, env),
        _ => unreachable!("CleanupPush verified Func TypeId"),
    };
    let Some(callee) = function else {
        return Err(Diagnostic::runtime_fault(
            "E-VM-NULL-CALL",
            "attempted scope cleanup through null function value",
            "register a valid cleanup function or closure",
            Some(source),
        ));
    };
    if frames.len() >= max_frames {
        return Err(Diagnostic::project_config(
            "E-VM-FRAME-BUDGET",
            "execution call depth budget is exhausted",
            "increase max_frames or inspect recursive destructors",
        ));
    }
    let mut called = FrameV2::new(verified, callee);
    if let Some(handle) = env {
        called.locals[0] = Some(VmValue::Pointer { handle });
    }
    called.is_cleanup_frame = true;
    called.is_unwind_cleanup_frame = is_unwind;
    called.stack_base = stack.len();
    frames.push(called);
    Ok(())
}

fn step_exc_unwind_frames(
    verified: &VerifiedIrV2,
    frames: &mut Vec<FrameV2>,
    stack: &mut Vec<VmValue>,
    mem: &mut MemoryStore,
    active_exception: &mut Option<(TypeId, VmValue, SourceSpan)>,
    max_frames: usize,
) -> Option<Box<Diagnostic>> {
    loop {
        let depth = frames.len();
        let Some(top) = frames.last_mut() else {
            if let Some((_, val, span)) = active_exception.take() {
                return Some(Diagnostic::runtime_fault(
                    "E-VM-UNCAUGHT-EXCEPTION",
                    format!("uncaught exception: {}", val.display_cli()),
                    "handle the exception with a matching try/catch or try/except block",
                    Some(&span),
                ));
            }
            return None;
        };
        let target_scope = top.try_handlers.last().map(|h| h.scope_depth);
        let should_run_cleanup = match (top.cleanups.last(), target_scope) {
            (Some((sd, _)), Some(ts)) => *sd > ts,
            (Some(_), None) => true,
            (None, _) => false,
        };
        if should_run_cleanup {
            let (_, thunk) = top.cleanups.pop().expect("cleanup");
            let source = active_exception
                .as_ref()
                .map(|(_, _, s)| s.clone())
                .unwrap_or_else(|| SourceSpan {
                    file: String::new(),
                    start: 0,
                    end: 0,
                });
            if let Err(err) =
                push_cleanup_frame(verified, frames, stack, thunk, max_frames, true, &source)
            {
                return Some(err);
            }
            return None;
        }
        if let Some(handler) = top.try_handlers.pop() {
            while top.scope_depth > handler.scope_depth {
                mem.release_scope(depth, top.scope_depth);
                top.scope_depth -= 1;
            }
            let matches_ty = active_exception
                .as_ref()
                .is_some_and(|(et, _, _)| *et == handler.exc_ty);
            if !matches_ty {
                continue;
            }
            top.exc_unwinding = false;
            top.caught_exception = active_exception.take();
            stack.truncate(handler.stack_height);
            top.jump(handler.catch_block);
            return None;
        }
        // No handler in this frame: release its stack allocations and unwind into caller.
        mem.release_frame(depth);
        let popped = frames.pop().expect("top frame");
        stack.truncate(popped.stack_base);
        if let Some(caller) = frames.last_mut() {
            caller.exc_unwinding = true;
            caller.pending_return = None;
            stack.truncate(caller.stack_base);
        }
    }
}

fn push_defer_thunk_frame(
    verified: &VerifiedIrV2,
    frames: &mut Vec<FrameV2>,
    stack: &[VmValue],
    thunk: VmValue,
    max_frames: usize,
    source: &SourceSpan,
) -> DiagnosticResult<()> {
    let (function, env) = match thunk {
        VmValue::FuncPtr { function } => (function, None),
        VmValue::Closure { function, env } => (function, env),
        _ => unreachable!("DeferPush verified Func TypeId"),
    };
    let Some(callee) = function else {
        return Err(Diagnostic::runtime_fault(
            "E-VM-NULL-CALL",
            "attempted deferred call through nil function value",
            "check function value before deferring",
            Some(source),
        ));
    };
    if frames.len() >= max_frames {
        return Err(Diagnostic::project_config(
            "E-VM-FRAME-BUDGET",
            "execution call depth budget is exhausted",
            "increase max_frames or inspect recursive calls",
        ));
    }
    let mut called = FrameV2::new(verified, callee);
    if let Some(handle) = env {
        called.locals[0] = Some(VmValue::Pointer { handle });
    }
    called.is_defer_frame = true;
    called.is_defer_wrapper = true;
    called.stack_base = stack.len();
    frames.push(called);
    Ok(())
}

fn step_unwind_frames(
    verified: &VerifiedIrV2,
    frames: &mut Vec<FrameV2>,
    stack: &mut Vec<VmValue>,
    mem: &mut MemoryStore,
    active_panic: &mut Option<(VmValue, SourceSpan)>,
    max_frames: usize,
) -> Option<Box<Diagnostic>> {
    let program = verified.program();
    loop {
        let Some(top) = frames.last_mut() else {
            if let Some((_, span)) = active_panic.take() {
                return Some(Diagnostic::runtime_fault(
                    "E-VM-PANIC",
                    "unrecovered Go panic",
                    "catch panics using recover() inside a deferred function",
                    Some(&span),
                ));
            }
            return None;
        };
        if let Some(thunk) = top.defers.pop() {
            let source = active_panic
                .as_ref()
                .map(|(_, s)| s.clone())
                .unwrap_or_else(|| SourceSpan {
                    file: String::new(),
                    start: 0,
                    end: 0,
                });
            if let Err(err) =
                push_defer_thunk_frame(verified, frames, stack, thunk, max_frames, &source)
            {
                return Some(err);
            }
            return None;
        }
        // All defers in `top` have completed.
        if active_panic.is_none() {
            top.unwinding = false;
            if let Some(rb) = top.recover_block {
                top.jump(rb);
                return None;
            }
            // No recover block: return default zero values for this frame and resume caller.
            let res_tys: Vec<TypeId> = program.functions[top.function].results.clone();
            let depth = frames.len();
            mem.release_frame(depth);
            let popped = frames.pop().expect("top frame");
            stack.truncate(popped.stack_base);
            for rty in res_tys {
                stack.push(zero_value(&program.type_table, rty));
            }
            if frames.last().is_some_and(|f| f.unwinding) {
                continue;
            }
            return None;
        }
        // Still panicking: pop this frame and propagate to caller.
        let depth = frames.len();
        mem.release_frame(depth);
        let popped = frames.pop().expect("top frame");
        stack.truncate(popped.stack_base);
        if let Some(caller) = frames.last_mut() {
            caller.unwinding = true;
            stack.truncate(caller.stack_base);
        }
    }
}

fn eval_complex_inst(elem: FloatWidth, op: ComplexOp, stack: &mut Vec<VmValue>) {
    match (elem, op) {
        (FloatWidth::F32, ComplexOp::Make) => {
            let VmValue::Float32 { bits: im } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let VmValue::Float32 { bits: re } = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(VmValue::Complex64 {
                re_bits: re,
                im_bits: im,
            });
        }
        (FloatWidth::F64, ComplexOp::Make) => {
            let VmValue::Float64 { bits: im } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let VmValue::Float64 { bits: re } = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(VmValue::Complex128 {
                re_bits: re,
                im_bits: im,
            });
        }
        (FloatWidth::F32, ComplexOp::Real) => {
            let VmValue::Complex64 { re_bits, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(VmValue::Float32 { bits: re_bits });
        }
        (FloatWidth::F32, ComplexOp::Imag) => {
            let VmValue::Complex64 { im_bits, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(VmValue::Float32 { bits: im_bits });
        }
        (FloatWidth::F64, ComplexOp::Real) => {
            let VmValue::Complex128 { re_bits, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(VmValue::Float64 { bits: re_bits });
        }
        (FloatWidth::F64, ComplexOp::Imag) => {
            let VmValue::Complex128 { im_bits, .. } = stack.pop().expect("stack") else {
                unreachable!()
            };
            stack.push(VmValue::Float64 { bits: im_bits });
        }
        (FloatWidth::F32, ComplexOp::Neg) => {
            let VmValue::Complex64 { re_bits, im_bits } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let (re, im) = eval_complex64_op(NumericComplexOp::Neg, (re_bits, im_bits), (0, 0));
            stack.push(VmValue::Complex64 {
                re_bits: re,
                im_bits: im,
            });
        }
        (FloatWidth::F64, ComplexOp::Neg) => {
            let VmValue::Complex128 { re_bits, im_bits } = stack.pop().expect("stack") else {
                unreachable!()
            };
            let (re, im) = eval_complex128_op(NumericComplexOp::Neg, (re_bits, im_bits), (0, 0));
            stack.push(VmValue::Complex128 {
                re_bits: re,
                im_bits: im,
            });
        }
        (FloatWidth::F32, op) => {
            let VmValue::Complex64 {
                re_bits: rr,
                im_bits: ri,
            } = stack.pop().expect("stack")
            else {
                unreachable!()
            };
            let VmValue::Complex64 {
                re_bits: lr,
                im_bits: li,
            } = stack.pop().expect("stack")
            else {
                unreachable!()
            };
            let (re, im) = eval_complex64_op(to_num_complex_op(op), (lr, li), (rr, ri));
            stack.push(VmValue::Complex64 {
                re_bits: re,
                im_bits: im,
            });
        }
        (FloatWidth::F64, op) => {
            let VmValue::Complex128 {
                re_bits: rr,
                im_bits: ri,
            } = stack.pop().expect("stack")
            else {
                unreachable!()
            };
            let VmValue::Complex128 {
                re_bits: lr,
                im_bits: li,
            } = stack.pop().expect("stack")
            else {
                unreachable!()
            };
            let (re, im) = eval_complex128_op(to_num_complex_op(op), (lr, li), (rr, ri));
            stack.push(VmValue::Complex128 {
                re_bits: re,
                im_bits: im,
            });
        }
    }
}

fn eval_cast(
    table: &TypeTable,
    mem: &mut MemoryStore,
    value: VmValue,
    to_kind: &TypeKind,
    mode: CastMode,
    source: &SourceSpan,
) -> DiagnosticResult<VmValue> {
    match (mode, value, to_kind) {
        (CastMode::PtrToPtr, VmValue::Pointer { handle }, TypeKind::Pointer { .. }) => {
            Ok(VmValue::Pointer { handle })
        }
        (CastMode::BytesToString, VmValue::Slice { data, len, .. }, TypeKind::String) => {
            if len == 0 || data.is_null() {
                return Ok(VmValue::String { bytes: Vec::new() });
            }
            let raw = mem.read_raw(data, len, 1, source)?.to_vec();
            Ok(VmValue::String { bytes: raw })
        }
        (CastMode::StringToBytes, VmValue::String { bytes }, TypeKind::Slice { elem }) => {
            let len = bytes.len();
            let data = mem.alloc(len, 1, AllocKind::SliceBacking, false, source)?;
            if len > 0 {
                mem.write_raw(data, &bytes, 1, source)?;
            }
            Ok(VmValue::Slice {
                elem_ty: *elem,
                data,
                len,
                cap: len,
            })
        }
        (CastMode::RunesToString, VmValue::Slice { data, len, .. }, TypeKind::String) => {
            let mut out = String::new();
            for i in 0..len {
                let p = PtrHandle {
                    offset: data.offset + (i as i64) * 4,
                    ..data
                };
                let b = mem.read_raw(p, 4, 4, source)?;
                let code = i32::from_le_bytes(b.try_into().unwrap());
                let ch = u32::try_from(code)
                    .ok()
                    .and_then(char::from_u32)
                    .unwrap_or('\u{FFFD}');
                out.push(ch);
            }
            Ok(VmValue::String {
                bytes: out.into_bytes(),
            })
        }
        (CastMode::StringToRunes, VmValue::String { bytes }, TypeKind::Slice { elem }) => {
            let text = String::from_utf8_lossy(&bytes);
            let runes: Vec<i32> = text.chars().map(|c| c as i32).collect();
            let len = runes.len();
            let data = mem.alloc(len * 4, 4, AllocKind::SliceBacking, false, source)?;
            for (i, r) in runes.iter().enumerate() {
                let p = PtrHandle {
                    offset: data.offset + (i as i64) * 4,
                    ..data
                };
                mem.write_raw(p, &r.to_le_bytes(), 4, source)?;
            }
            Ok(VmValue::Slice {
                elem_ty: *elem,
                data,
                len,
                cap: len,
            })
        }
        (
            CastMode::RuneToString,
            VmValue::Int {
                width,
                signed,
                bits,
            },
            TypeKind::String,
        ) => {
            let code = if signed {
                sign_extend(bits, width.bits())
            } else {
                truncate_bits(bits, width.bits()) as i64
            };
            let ch = u32::try_from(code)
                .ok()
                .and_then(char::from_u32)
                .unwrap_or('\u{FFFD}');
            let mut buf = [0_u8; 4];
            let s = ch.encode_utf8(&mut buf);
            Ok(VmValue::String {
                bytes: s.as_bytes().to_vec(),
            })
        }
        (
            CastMode::IntToInt,
            VmValue::Int {
                width: fw,
                signed: fs,
                bits,
            },
            TypeKind::Int {
                width: tw,
                signed: ts,
            },
        ) => Ok(VmValue::Int {
            width: *tw,
            signed: *ts,
            bits: eval_int_cast(fw.bits(), fs, tw.bits(), bits),
        }),
        (
            CastMode::IntToFloat,
            VmValue::Int {
                width: fw,
                signed: fs,
                bits,
            },
            TypeKind::Float {
                width: FloatWidth::F32,
            },
        ) => Ok(VmValue::Float32 {
            bits: eval_int_to_f32(fw.bits(), fs, bits),
        }),
        (
            CastMode::IntToFloat,
            VmValue::Int {
                width: fw,
                signed: fs,
                bits,
            },
            TypeKind::Float {
                width: FloatWidth::F64,
            },
        ) => Ok(VmValue::Float64 {
            bits: eval_int_to_f64(fw.bits(), fs, bits),
        }),
        (CastMode::FloatToIntC11, VmValue::Float32 { bits }, TypeKind::Int { width, signed }) => {
            let out = eval_float_to_int_c11(f64::from(f32::from_bits(bits)), width.bits(), *signed)
                .map_err(|_| {
                    Diagnostic::runtime_fault(
                        "E-VM-FLOAT-TO-INT",
                        "float-to-integer conversion out of range or NaN",
                        "ensure the floating-point value fits within the target integer range",
                        Some(source),
                    )
                })?;
            Ok(VmValue::Int {
                width: *width,
                signed: *signed,
                bits: out,
            })
        }
        (CastMode::FloatToIntC11, VmValue::Float64 { bits }, TypeKind::Int { width, signed }) => {
            let out = eval_float_to_int_c11(f64::from_bits(bits), width.bits(), *signed).map_err(
                |_| {
                    Diagnostic::runtime_fault(
                        "E-VM-FLOAT-TO-INT",
                        "float-to-integer conversion out of range or NaN",
                        "ensure the floating-point value fits within the target integer range",
                        Some(source),
                    )
                },
            )?;
            Ok(VmValue::Int {
                width: *width,
                signed: *signed,
                bits: out,
            })
        }
        (CastMode::FloatToIntGo, VmValue::Float32 { bits }, TypeKind::Int { width, signed }) => {
            Ok(VmValue::Int {
                width: *width,
                signed: *signed,
                bits: eval_float_to_int_go(f64::from(f32::from_bits(bits)), width.bits(), *signed),
            })
        }
        (CastMode::FloatToIntGo, VmValue::Float64 { bits }, TypeKind::Int { width, signed }) => {
            Ok(VmValue::Int {
                width: *width,
                signed: *signed,
                bits: eval_float_to_int_go(f64::from_bits(bits), width.bits(), *signed),
            })
        }
        (
            CastMode::FloatToFloat,
            VmValue::Float32 { bits },
            TypeKind::Float {
                width: FloatWidth::F64,
            },
        ) => Ok(VmValue::Float64 {
            bits: eval_f32_to_f64(bits),
        }),
        (
            CastMode::FloatToFloat,
            VmValue::Float64 { bits },
            TypeKind::Float {
                width: FloatWidth::F32,
            },
        ) => Ok(VmValue::Float32 {
            bits: eval_f64_to_f32(bits),
        }),
        (CastMode::FloatToFloat, same, _) => Ok(same),
        (CastMode::ScalarToBool, val, TypeKind::Bool) => {
            let truthy = match val {
                VmValue::Bool { value } => value,
                VmValue::Int { width, bits, .. } => truncate_bits(bits, width.bits()) != 0,
                VmValue::Float32 { bits } => f32::from_bits(bits) != 0.0,
                VmValue::Float64 { bits } => f64::from_bits(bits) != 0.0,
                VmValue::Complex64 { re_bits, im_bits } => {
                    f32::from_bits(re_bits) != 0.0 || f32::from_bits(im_bits) != 0.0
                }
                VmValue::Complex128 { re_bits, im_bits } => {
                    f64::from_bits(re_bits) != 0.0 || f64::from_bits(im_bits) != 0.0
                }
                VmValue::Pointer { handle } => !handle.is_null(),
                VmValue::FuncPtr { function } => function.is_some(),
                _ => unreachable!(),
            };
            Ok(VmValue::Bool { value: truthy })
        }
        (CastMode::BoolToInt, VmValue::Bool { value }, TypeKind::Int { width, signed }) => {
            Ok(VmValue::Int {
                width: *width,
                signed: *signed,
                bits: u64::from(value),
            })
        }
        (
            CastMode::FloatToComplex,
            VmValue::Float32 { bits },
            TypeKind::Complex {
                elem: FloatWidth::F32,
            },
        ) => Ok(VmValue::Complex64 {
            re_bits: bits,
            im_bits: 0,
        }),
        (
            CastMode::FloatToComplex,
            VmValue::Float32 { bits },
            TypeKind::Complex {
                elem: FloatWidth::F64,
            },
        ) => Ok(VmValue::Complex128 {
            re_bits: eval_f32_to_f64(bits),
            im_bits: 0,
        }),
        (
            CastMode::FloatToComplex,
            VmValue::Float64 { bits },
            TypeKind::Complex {
                elem: FloatWidth::F32,
            },
        ) => Ok(VmValue::Complex64 {
            re_bits: eval_f64_to_f32(bits),
            im_bits: 0,
        }),
        (
            CastMode::FloatToComplex,
            VmValue::Float64 { bits },
            TypeKind::Complex {
                elem: FloatWidth::F64,
            },
        ) => Ok(VmValue::Complex128 {
            re_bits: bits,
            im_bits: 0,
        }),
        (
            CastMode::ComplexToComplex,
            VmValue::Complex64 { re_bits, im_bits },
            TypeKind::Complex {
                elem: FloatWidth::F64,
            },
        ) => Ok(VmValue::Complex128 {
            re_bits: eval_f32_to_f64(re_bits),
            im_bits: eval_f32_to_f64(im_bits),
        }),
        (
            CastMode::ComplexToComplex,
            VmValue::Complex128 { re_bits, im_bits },
            TypeKind::Complex {
                elem: FloatWidth::F32,
            },
        ) => Ok(VmValue::Complex64 {
            re_bits: eval_f64_to_f32(re_bits),
            im_bits: eval_f64_to_f32(im_bits),
        }),
        (CastMode::ChanToDir, VmValue::Chan { elem_ty, chan_id }, TypeKind::Chan { .. }) => {
            Ok(VmValue::Chan { elem_ty, chan_id })
        }
        (CastMode::ComplexToComplex, same, _) => Ok(same),
        _ => {
            let _ = table;
            unreachable!("verified cast combination")
        }
    }
}

fn validate_limits(limits: RunLimitsV2) -> DiagnosticResult<()> {
    if limits.max_steps == 0 || limits.max_steps > MAX_STEP_BUDGET {
        return Err(Diagnostic::project_config(
            "E-VM-BUDGET",
            "execution step budget is invalid or exceeds maximum",
            "use max_steps between 1 and 10000000",
        ));
    }
    if limits.max_frames == 0 || limits.max_frames > MAX_FRAME_BUDGET {
        return Err(Diagnostic::project_config(
            "E-VM-FRAME-BUDGET",
            "execution call depth budget is invalid or exceeds maximum",
            "use max_frames between 1 and 1024",
        ));
    }
    if limits.max_memory_bytes == 0 || limits.max_memory_bytes > MAX_MEMORY_BUDGET {
        return Err(Diagnostic::project_config(
            "E-VM-MEMORY-BUDGET",
            "execution memory budget is invalid or exceeds maximum",
            "use max_memory_bytes between 1 and 67108864",
        ));
    }
    if limits.max_goroutines == 0 || limits.max_goroutines > MAX_GOROUTINE_BUDGET {
        return Err(Diagnostic::project_config(
            "E-VM-GOROUTINE-BUDGET",
            "execution goroutine budget is invalid or exceeds maximum",
            "use max_goroutines between 1 and 4096",
        ));
    }
    if limits.quantum_steps == 0 || limits.quantum_steps > MAX_QUANTUM_STEPS {
        return Err(Diagnostic::project_config(
            "E-VM-BUDGET",
            "execution quantum_steps is invalid or exceeds maximum",
            "use quantum_steps between 1 and 1024",
        ));
    }
    Ok(())
}

fn int_fault_diag(fault: IntFault, source: &SourceSpan) -> Box<Diagnostic> {
    match fault {
        IntFault::DivideByZero => Diagnostic::runtime_fault(
            "E-VM-DIVIDE-BY-ZERO",
            "integer division or remainder by zero",
            "use a nonzero divisor",
            Some(source),
        ),
        IntFault::Overflow => Diagnostic::runtime_fault(
            "E-VM-OVERFLOW",
            "signed integer operation overflowed",
            "use operands whose result fits in the target signed integer width",
            Some(source),
        ),
        IntFault::ShiftOverflow => Diagnostic::runtime_fault(
            "E-VM-SHIFT-OVERFLOW",
            "shift count is negative or >= operand bit width",
            "use a shift count in 0..bit_width",
            Some(source),
        ),
        IntFault::NegativeShift => Diagnostic::runtime_fault(
            "E-VM-NEGATIVE-SHIFT",
            "shift count cannot be negative",
            "use a non-negative shift count",
            Some(source),
        ),
    }
}

fn to_num_int_op(op: IntOp) -> NumericIntOp {
    match op {
        IntOp::Add => NumericIntOp::Add,
        IntOp::Sub => NumericIntOp::Sub,
        IntOp::Mul => NumericIntOp::Mul,
        IntOp::Div => NumericIntOp::Div,
        IntOp::Rem => NumericIntOp::Rem,
        IntOp::Neg => NumericIntOp::Neg,
        IntOp::BitAnd => NumericIntOp::BitAnd,
        IntOp::BitOr => NumericIntOp::BitOr,
        IntOp::BitXor => NumericIntOp::BitXor,
        IntOp::BitNot => NumericIntOp::BitNot,
        IntOp::Shl => NumericIntOp::Shl,
        IntOp::Shr => NumericIntOp::Shr,
    }
}

fn to_num_float_op(op: FloatOp) -> NumericFloatOp {
    match op {
        FloatOp::Add => NumericFloatOp::Add,
        FloatOp::Sub => NumericFloatOp::Sub,
        FloatOp::Mul => NumericFloatOp::Mul,
        FloatOp::Div => NumericFloatOp::Div,
        FloatOp::Neg => NumericFloatOp::Neg,
    }
}

fn to_num_complex_op(op: ComplexOp) -> NumericComplexOp {
    match op {
        ComplexOp::Add => NumericComplexOp::Add,
        ComplexOp::Sub => NumericComplexOp::Sub,
        ComplexOp::Mul => NumericComplexOp::Mul,
        ComplexOp::Div => NumericComplexOp::Div,
        ComplexOp::Neg => NumericComplexOp::Neg,
        _ => unreachable!(),
    }
}

fn to_num_cmp(op: CompareOpV2) -> NumericCmp {
    match op {
        CompareOpV2::Eq => NumericCmp::Eq,
        CompareOpV2::Ne => NumericCmp::Ne,
        CompareOpV2::Lt => NumericCmp::Lt,
        CompareOpV2::Le => NumericCmp::Le,
        CompareOpV2::Gt => NumericCmp::Gt,
        CompareOpV2::Ge => NumericCmp::Ge,
    }
}

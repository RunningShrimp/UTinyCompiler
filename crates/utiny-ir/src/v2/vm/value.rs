use super::*;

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

pub(super) fn normalize_bitfield(val: VmValue, bf: BitFieldSpec) -> VmValue {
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

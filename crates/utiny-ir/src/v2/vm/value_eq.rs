use super::*;

pub(super) fn vm_values_equal(lhs: &VmValue, rhs: &VmValue) -> bool {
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

use super::*;

mod bytes_ops;
mod class_lifecycle_ops;
mod container_ops;
mod conversion_ops;
mod fast_binop_ops;
mod fast_call_method;
mod fast_cmp_ops;
mod fast_getattr;
mod fast_getitem;
mod fast_iadd;
mod fast_setattr;
mod fast_setitem;
mod math_ops;
mod object_model_ops;
mod object_ops;
mod raw_ops;
mod sequence_ops;
mod text_ops;

/// Emits all atomic `__ut_*` IR v2 intrinsics into `functions` and returns their lookup table.
pub fn emit_all_intrinsics(types: &PyIrTypes, functions: &mut Vec<FunctionIrV2>) -> IntrinsicTable {
    let mut tbl = IntrinsicTable::default();
    let d = types.dyn_ty;
    let sp = rt_span();

    object_ops::emit_object_ops(types, functions, &mut tbl, d, &sp);
    container_ops::emit_container_ops(types, functions, &mut tbl, d, &sp);
    math_ops::emit_math_ops(types, functions, &mut tbl, d, &sp);
    conversion_ops::emit_conversion_ops(types, functions, &mut tbl, d, &sp);
    sequence_ops::emit_sequence_ops(types, functions, &mut tbl, d, &sp);
    bytes_ops::emit_bytes_ops(types, functions, &mut tbl, d, &sp);
    text_ops::emit_text_ops(types, functions, &mut tbl, d, &sp);
    class_lifecycle_ops::emit_class_lifecycle_ops(types, functions, &mut tbl, d, &sp);
    raw_ops::emit_raw_ops(types, functions, &mut tbl, d, &sp);
    object_model_ops::emit_object_model_ops(types, functions, &mut tbl, d, &sp);
    fast_binop_ops::emit_fast_binop_ops(types, functions, &mut tbl, d, &sp);
    fast_getitem::emit_fast_getitem(types, functions, &mut tbl, d, &sp);
    fast_cmp_ops::emit_fast_cmp_ops(types, functions, &mut tbl, d, &sp);
    fast_getattr::emit_fast_getattr(types, functions, &mut tbl, d, &sp);
    fast_call_method::emit_fast_call_method(types, functions, &mut tbl, d, &sp);
    fast_setattr::emit_fast_setattr(types, functions, &mut tbl, d, &sp);
    fast_iadd::emit_fast_iadd(types, functions, &mut tbl, d, &sp);
    fast_setitem::emit_fast_setitem(types, functions, &mut tbl, d, &sp);

    // 45. Emit class allocator functions `(args, kwargs) -> Object(cid)` for all built-in classes
    for &(cid, _, _) in BUILTIN_CLASSES {
        let fn_idx = emit_class_allocator(types, functions, cid);
        tbl.class_allocs.insert(cid, fn_idx);
    }

    tbl
}

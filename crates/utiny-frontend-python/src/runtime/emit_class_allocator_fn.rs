use super::*;

/// Emits a 0-overhead allocator function `(args: DynValue, kwargs: DynValue) -> Object(cid)`
/// for a given class ID so `CallDyn(cls.__alloc__, [], {})` creates an instance of `cid`.
pub fn emit_class_allocator(
    types: &PyIrTypes,
    functions: &mut Vec<FunctionIrV2>,
    cid: u32,
) -> usize {
    let d = types.dyn_ty;
    let mut fb = FnBuilder::new(format!("__ut_alloc_c{cid}"), vec![d, d], vec![d], d);
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeObject { class_id: cid },
        arity: 0,
        source: rt_span(),
    });
    fb.ret(1);
    let idx = functions.len();
    functions.push(fb.finish());
    idx
}

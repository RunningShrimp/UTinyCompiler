use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_fast_call_method_mro(
    fb: &mut FnBuilder,
    types: &PyIrTypes,
    d: TypeId,
    sp: &SourceSpan,
    slow: usize,
    mro_walk: usize,
    cid: usize,
) {
    // MRO walk for a class-level plain function.
    fb.switch_to(mro_walk);
    let cls = fb.alloc_local(d);
    let mro = fb.alloc_local(d);
    let mlen = fb.alloc_local(d);
    let idx = fb.alloc_local(d);
    fb.emit(InstructionV2::LoadLocal(4));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(b"_class_registry".to_vec()),
    });
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjGetAttr,
        arity: 2,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::LoadLocal(cid));
    fb.emit(InstructionV2::DynBox {
        from_ty: types.i64_ty,
    });
    fb.emit(InstructionV2::DynBinaryAt {
        op: DynBinaryOp::GetItem,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(cls));
    fb.emit(InstructionV2::LoadLocal(cls));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(b"__mro__".to_vec()),
    });
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjGetAttr,
        arity: 2,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(mro));
    fb.emit(InstructionV2::LoadLocal(mro));
    fb.emit(InstructionV2::DynUnaryAt {
        op: DynUnaryOp::Len,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::DynBox {
        from_ty: types.i64_ty,
    });
    fb.emit(InstructionV2::StoreLocal(mlen));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::BigInt("0".to_owned()),
    });
    fb.emit(InstructionV2::StoreLocal(idx));
    let loop_blk = fb.new_block();
    let body_blk = fb.new_block();
    fb.jump(loop_blk);
    fb.switch_to(loop_blk);
    fb.emit(InstructionV2::LoadLocal(idx));
    fb.emit(InstructionV2::LoadLocal(mlen));
    fb.emit(InstructionV2::DynBinaryAt {
        op: DynBinaryOp::Lt,
        source: sp.clone(),
    });
    fb.branch(body_blk, slow);
    fb.switch_to(body_blk);
    let cand = fb.alloc_local(d);
    fb.emit(InstructionV2::LoadLocal(mro));
    fb.emit(InstructionV2::LoadLocal(idx));
    fb.emit(InstructionV2::DynBinaryAt {
        op: DynBinaryOp::GetItem,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(cand));
    let next_blk = fb.new_block();
    fb.emit(InstructionV2::LoadLocal(cand));
    fb.emit(InstructionV2::LoadLocal(1));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjHasAttr,
        arity: 2,
        source: sp.clone(),
    });
    let hit_blk = fb.new_block();
    fb.branch(hit_blk, next_blk);
    fb.switch_to(hit_blk);
    // v = cand.name; must be a plain function (tag 12) else slow.
    fb.emit(InstructionV2::LoadLocal(cand));
    fb.emit(InstructionV2::LoadLocal(1));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjGetAttr,
        arity: 2,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(cand));
    fb.emit(InstructionV2::LoadLocal(cand));
    fb.emit(InstructionV2::DynUnaryAt {
        op: DynUnaryOp::TypeTag,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::ConstInt {
        ty: types.i32_ty,
        bits: 12,
    });
    fb.emit(InstructionV2::CompareAt {
        ty: types.i32_ty,
        op: CompareOpV2::Eq,
        source: sp.clone(),
    });
    let call_fn = fb.new_block();
    fb.branch(call_fn, slow);
    fb.switch_to(call_fn);
    // na = [obj]; ListExtend(na, args); CallDyn(v, na, kwargs)
    let na = fb.alloc_local(d);
    fb.emit(InstructionV2::LoadLocal(0));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeList,
        arity: 1,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(na));
    fb.emit(InstructionV2::LoadLocal(na));
    fb.emit(InstructionV2::LoadLocal(2));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ListExtend,
        arity: 2,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::LoadLocal(cand));
    fb.emit(InstructionV2::LoadLocal(na));
    fb.emit(InstructionV2::LoadLocal(3));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::CallDyn,
        arity: 2,
        source: sp.clone(),
    });
    fb.ret(1);
    fb.switch_to(next_blk);
    fb.emit(InstructionV2::LoadLocal(idx));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::BigInt("1".to_owned()),
    });
    fb.emit(InstructionV2::DynBinaryAt {
        op: DynBinaryOp::Add,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(idx));
    fb.jump(loop_blk);
}

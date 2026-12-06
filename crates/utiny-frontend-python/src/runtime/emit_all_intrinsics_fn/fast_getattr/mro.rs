use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_fast_getattr_mro(
    fb: &mut FnBuilder,
    types: &PyIrTypes,
    d: TypeId,
    sp: &SourceSpan,
    slow: usize,
    have_probe: usize,
    probe: usize,
    cid: usize,
) {
    // MRO walk for a class-level attr named `name`: if none, return probe.
    let cls = fb.alloc_local(d);
    let mro = fb.alloc_local(d);
    let idx = fb.alloc_local(d);
    let mlen = fb.alloc_local(d);
    // cls = bmod._class_registry[cid]
    fb.emit(InstructionV2::LoadLocal(2));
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
    fb.branch(body_blk, have_probe);
    // wait: reuse have_probe? no — use a dedicated "found probe" target = slow
    fb.switch_to(body_blk);
    let next_blk = fb.new_block();
    fb.emit(InstructionV2::LoadLocal(mro));
    fb.emit(InstructionV2::LoadLocal(idx));
    fb.emit(InstructionV2::DynBinaryAt {
        op: DynBinaryOp::GetItem,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::LoadLocal(1));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjHasAttr,
        arity: 2,
        source: sp.clone(),
    });
    fb.branch(slow, next_blk);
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
    // Return probe when MRO has no class-level attr.
    fb.switch_to(have_probe);
    fb.emit(InstructionV2::LoadLocal(probe));
    fb.ret(1);
}

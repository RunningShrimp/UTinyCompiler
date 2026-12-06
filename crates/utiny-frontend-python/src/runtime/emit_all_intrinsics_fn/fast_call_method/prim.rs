use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_fast_call_method_prim(
    fb: &mut FnBuilder,
    types: &PyIrTypes,
    d: TypeId,
    sp: &SourceSpan,
    slow: usize,
    prim_blk: usize,
) {
    // ---- primitive path: _PRIM_METHODS[tag][name] with obj prepended ----
    fb.switch_to(prim_blk);
    let tbl = fb.alloc_local(d);
    fb.emit(InstructionV2::LoadLocal(4));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(b"_PRIM_METHODS".to_vec()),
    });
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjGetAttr,
        arity: 2,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::LoadLocal(0));
    fb.emit(InstructionV2::DynUnaryAt {
        op: DynUnaryOp::TypeTag,
        source: sp.clone(),
    });
    let tag_box = fb.alloc_local(types.i32_ty);
    fb.emit(InstructionV2::StoreLocal(tag_box));
    fb.emit(InstructionV2::LoadLocal(tag_box));
    fb.emit(InstructionV2::DynBox {
        from_ty: types.i32_ty,
    });
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Null,
    });
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::DictGetDefault,
        arity: 3,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(tbl));
    fb.emit(InstructionV2::LoadLocal(tbl));
    fb.emit(InstructionV2::DynUnaryAt {
        op: DynUnaryOp::TypeTag,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::ConstInt {
        ty: types.i32_ty,
        bits: 9,
    });
    fb.emit(InstructionV2::CompareAt {
        ty: types.i32_ty,
        op: CompareOpV2::Eq,
        source: sp.clone(),
    });
    let tbl_ok = fb.new_block();
    fb.branch(tbl_ok, slow);
    fb.switch_to(tbl_ok);
    fb.emit(InstructionV2::LoadLocal(tbl));
    fb.emit(InstructionV2::LoadLocal(1));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Null,
    });
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::DictGetDefault,
        arity: 3,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(tbl));
    fb.emit(InstructionV2::LoadLocal(tbl));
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
    let call_prim = fb.new_block();
    fb.branch(call_prim, slow);
    fb.switch_to(call_prim);
    let na2 = fb.alloc_local(d);
    fb.emit(InstructionV2::LoadLocal(0));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeList,
        arity: 1,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(na2));
    fb.emit(InstructionV2::LoadLocal(na2));
    fb.emit(InstructionV2::LoadLocal(2));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ListExtend,
        arity: 2,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::LoadLocal(tbl));
    fb.emit(InstructionV2::LoadLocal(na2));
    fb.emit(InstructionV2::LoadLocal(3));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::CallDyn,
        arity: 2,
        source: sp.clone(),
    });
    fb.ret(1);
}

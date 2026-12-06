use super::*;

pub(super) fn emit_bytes_ops(
    types: &PyIrTypes,
    functions: &mut Vec<FunctionIrV2>,
    tbl: &mut IntrinsicTable,
    d: TypeId,
    sp: &SourceSpan,
) {
    let mut reg = |name: &str, arity: usize, f: FunctionIrV2| {
        let idx = functions.len();
        functions.push(f);
        tbl.funcs.insert(name.to_owned(), (idx, arity));
    };

    // 29. __ut_str_to_bytes(s) -> bytes, __ut_bytes_to_str(b) -> str
    {
        let mut fb = FnBuilder::new("__ut_bytes_to_str", vec![d], vec![d], d);
        let len_slot = fb.alloc_local(types.i64_ty);
        let idx_slot = fb.alloc_local(types.i64_ty);
        let slice_slot = fb.alloc_local(types.u8_slice_ty);
        let head = fb.new_block();
        let body = fb.new_block();
        let done = fb.new_block();

        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Len,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(len_slot));
        fb.emit(InstructionV2::LoadLocal(len_slot));
        fb.emit(InstructionV2::SliceMakeAt {
            slice_ty: types.u8_slice_ty,
            has_cap: false,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(slice_slot));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 0,
        });
        fb.emit(InstructionV2::StoreLocal(idx_slot));
        fb.jump(head);

        fb.switch_to(head);
        fb.emit(InstructionV2::LoadLocal(idx_slot));
        fb.emit(InstructionV2::LoadLocal(len_slot));
        fb.emit(InstructionV2::CompareAt {
            ty: types.i64_ty,
            op: CompareOpV2::Lt,
            source: sp.clone(),
        });
        fb.branch(body, done);

        fb.switch_to(body);
        fb.emit(InstructionV2::LoadLocal(slice_slot));
        fb.emit(InstructionV2::LoadLocal(idx_slot));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(idx_slot));
        fb.emit(InstructionV2::DynBox {
            from_ty: types.i64_ty,
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynUnboxAt {
            to_ty: types.u8_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::SliceSetAt {
            slice_ty: types.u8_slice_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(idx_slot));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 1,
        });
        fb.emit(InstructionV2::IntOpAt {
            ty: types.i64_ty,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(idx_slot));
        fb.jump(head);

        fb.switch_to(done);
        fb.emit(InstructionV2::LoadLocal(slice_slot));
        fb.emit(InstructionV2::CastAt {
            from: types.u8_slice_ty,
            to: types.string_ty,
            mode: CastMode::BytesToString,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.string_ty,
        });
        fb.ret(1);
        reg("__ut_bytes_to_str", 1, fb.finish());
    }
}

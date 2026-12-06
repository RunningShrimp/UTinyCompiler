use super::*;

pub(super) fn emit_sequence_ops(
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

    // 28. __ut_list_to_tuple(lst) -> tuple (builds a DynVal::Tuple from a DynVal::List)
    {
        let mut fb = FnBuilder::new("__ut_list_to_tuple", vec![d], vec![d], d);
        let out_slot = fb.alloc_local(d);
        let len_slot = fb.alloc_local(types.i64_ty);
        let idx_slot = fb.alloc_local(types.i64_ty);
        let head = fb.new_block();
        let body = fb.new_block();
        let done = fb.new_block();

        // out = ()
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeTuple,
            arity: 0,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(out_slot));
        // len = len(lst)
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Len,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(len_slot));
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
        fb.emit(InstructionV2::LoadLocal(out_slot));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(idx_slot));
        fb.emit(InstructionV2::DynBox {
            from_ty: types.i64_ty,
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeTuple,
            arity: 1,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Add,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(out_slot));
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
        fb.emit(InstructionV2::LoadLocal(out_slot));
        fb.ret(1);
        reg("__ut_list_to_tuple", 1, fb.finish());
    }
}

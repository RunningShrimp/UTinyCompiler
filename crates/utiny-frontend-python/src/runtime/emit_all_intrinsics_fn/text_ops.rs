use super::*;

pub(super) fn emit_text_ops(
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

    // 30. __ut_str_to_byte_list(s) -> list[int] (UTF-8 bytes of str)
    {
        let mut fb = FnBuilder::new("__ut_str_to_byte_list", vec![d], vec![d], d);
        let str_slot = fb.alloc_local(types.string_ty);
        let len_slot = fb.alloc_local(types.i64_ty);
        let idx_slot = fb.alloc_local(types.i64_ty);
        let out_slot = fb.alloc_local(d);
        let head = fb.new_block();
        let body = fb.new_block();
        let done = fb.new_block();

        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnboxAt {
            to_ty: types.string_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(str_slot));
        fb.emit(InstructionV2::LoadLocal(str_slot));
        fb.emit(InstructionV2::StringLen);
        fb.emit(InstructionV2::StoreLocal(len_slot));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 0,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(out_slot));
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
        fb.emit(InstructionV2::LoadLocal(str_slot));
        fb.emit(InstructionV2::LoadLocal(idx_slot));
        fb.emit(InstructionV2::StringIndexAt { source: sp.clone() });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.u8_ty,
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ListPush,
            arity: 2,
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
        fb.emit(InstructionV2::LoadLocal(out_slot));
        fb.ret(1);
        reg("__ut_str_to_byte_list", 1, fb.finish());
    }

    // 31. __ut_byte_table() -> list of 256 single-byte `bytes` objects for O(1) runtime bytes construction
    {
        let mut fb = FnBuilder::new("__ut_byte_table", vec![], vec![d], d);
        for b in 0..=255_u8 {
            fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Bytes(vec![b]),
            });
        }
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 256,
            source: sp.clone(),
        });
        fb.ret(1);
        reg("__ut_byte_table", 0, fb.finish());
    }
}

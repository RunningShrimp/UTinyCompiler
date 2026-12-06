use super::*;

pub(super) fn emit_fast_setitem(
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

    // 44. __ut_fast_setitem(a, i, v, bmod): list int index / dict set fast path.
    {
        let mut fb = FnBuilder::new("__ut_fast_setitem", vec![d, d, d, d], vec![d], d);
        let slow = fb.new_block();
        let not_dict = fb.new_block();
        // dict fast path: tag(a) == 9 -> raw SetItem
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        let otag = fb.alloc_local(types.i32_ty);
        fb.emit(InstructionV2::StoreLocal(otag));
        fb.emit(InstructionV2::LoadLocal(otag));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 9,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let dict_blk = fb.new_block();
        fb.branch(dict_blk, not_dict);
        fb.switch_to(dict_blk);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::SetItem,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.ret(1);
        // list fast path: tag(a) == 8 and int key with bounds
        fb.switch_to(not_dict);
        let key_ok = fb.new_block();
        let key_bool = fb.new_block();
        let ktag = fb.alloc_local(types.i32_ty);
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(ktag));
        fb.emit(InstructionV2::LoadLocal(ktag));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 2,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(key_ok, key_bool);
        fb.switch_to(key_bool);
        fb.emit(InstructionV2::LoadLocal(ktag));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 1,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(key_ok, slow);
        fb.switch_to(key_ok);
        fb.emit(InstructionV2::LoadLocal(otag));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 8,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let list_blk = fb.new_block();
        fb.branch(list_blk, slow);
        fb.switch_to(list_blk);
        // bounds: j = key; if j < 0: j += len; if j < 0 or j >= len: slow
        let j = fb.alloc_local(d);
        let len_t = fb.alloc_local(d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Len,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.i64_ty,
        });
        fb.emit(InstructionV2::StoreLocal(len_t));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::StoreLocal(j));
        let neg_blk = fb.new_block();
        let nonneg = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt("0".to_owned()),
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Lt,
            source: sp.clone(),
        });
        fb.branch(neg_blk, nonneg);
        fb.switch_to(neg_blk);
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::LoadLocal(len_t));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Add,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(j));
        fb.jump(nonneg);
        fb.switch_to(nonneg);
        let lo_ok = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt("0".to_owned()),
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Lt,
            source: sp.clone(),
        });
        fb.branch(slow, lo_ok);
        fb.switch_to(lo_ok);
        let set_blk = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::LoadLocal(len_t));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Ge,
            source: sp.clone(),
        });
        fb.branch(slow, set_blk);
        fb.switch_to(set_blk);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::SetItem,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.ret(1);
        // slow: CallDyn(bmod.__utiny_setitem, [a, i, v], {})
        fb.switch_to(slow);
        fb.emit(InstructionV2::LoadLocal(3));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__utiny_setitem".to_vec()),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjGetAttr,
            arity: 2,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeDict,
            arity: 0,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::CallDyn,
            arity: 2,
            source: sp.clone(),
        });
        fb.ret(1);
        reg("__ut_fast_setitem", 4, fb.finish());
    }
}

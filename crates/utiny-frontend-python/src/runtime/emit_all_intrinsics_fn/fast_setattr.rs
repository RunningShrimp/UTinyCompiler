use super::*;

pub(super) fn emit_fast_setattr(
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

    // 42. __ut_fast_setattr(obj, name, val, bmod): property-fset check then raw set.
    {
        let mut fb = FnBuilder::new("__ut_fast_setattr", vec![d, d, d, d], vec![d], d);
        let slow = fb.new_block();
        let set_raw = fb.new_block();
        // tag(obj) == 11 else slow (primitive attr set is an error via helper)
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 11,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(set_raw, slow);
        // Slow path: CallDyn(bmod.__utiny_setattr, [obj, name, val], {})
        fb.switch_to(slow);
        fb.emit(InstructionV2::LoadLocal(3));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__utiny_setattr".to_vec()),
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
        // Raw path: defer entirely to the helper when the class defines a data
        // descriptor named `name` (property): reuse __ut_fast_getattr's MRO walk? To
        // keep this cheap, do a direct MRO scan with ObjHasAttr and fall to slow when
        // any class-level attr exists.
        fb.switch_to(set_raw);
        let cid = fb.alloc_local(types.i64_ty);
        let cls = fb.alloc_local(d);
        let mro = fb.alloc_local(d);
        let idx = fb.alloc_local(d);
        let mlen = fb.alloc_local(d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjClassId,
            arity: 1,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(cid));
        fb.emit(InstructionV2::LoadLocal(3));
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
        let done_blk = fb.new_block();
        fb.jump(loop_blk);
        fb.switch_to(loop_blk);
        fb.emit(InstructionV2::LoadLocal(idx));
        fb.emit(InstructionV2::LoadLocal(mlen));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Lt,
            source: sp.clone(),
        });
        fb.branch(body_blk, done_blk);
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
        // If any class-level attr named `name` exists, it may be a descriptor: slow.
        let is_prop = fb.new_block();
        fb.branch(is_prop, next_blk);
        fb.switch_to(is_prop);
        // Check the class attr is a property (cid 28) before choosing slow.
        fb.emit(InstructionV2::LoadLocal(mro));
        fb.emit(InstructionV2::LoadLocal(idx));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjGetAttr,
            arity: 2,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjClassId,
            arity: 1,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 28,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i64_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(slow, done_blk);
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
        // No property found: raw instance-dict set.
        fb.switch_to(done_blk);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.ret(1);
        reg("__ut_fast_setattr", 4, fb.finish());
    }
}

use super::*;

pub(super) fn emit_fast_iadd(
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

    // 43. __ut_fast_iadd(a, b, bmod): list in-place extend fast path, else raw add /
    // dunder fallback (inlined __ut_fast_add body to keep the IR self-contained).
    {
        let mut fb = FnBuilder::new("__ut_fast_iadd", vec![d, d, d], vec![d], d);
        let slow = fb.new_block();
        let not_list = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 8,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let is_list = fb.new_block();
        fb.branch(is_list, not_list);
        fb.switch_to(is_list);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ListExtend,
            arity: 2,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(0));
        fb.ret(1);
        // Not a list: raw add when both operands are non-objects, else helper fallback.
        fb.switch_to(not_list);
        let slow2 = fb.new_block();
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
        fb.branch(slow, slow2);
        fb.switch_to(slow2);
        fb.emit(InstructionV2::LoadLocal(1));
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
        let fast = fb.new_block();
        fb.branch(slow, fast);
        fb.switch_to(fast);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Add,
            source: sp.clone(),
        });
        fb.ret(1);
        // slow: CallDyn(bmod.__utiny_add, [a, b], {})
        fb.switch_to(slow);
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__utiny_add".to_vec()),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjGetAttr,
            arity: 2,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 2,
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
        reg("__ut_fast_iadd", 3, fb.finish());
    }
}

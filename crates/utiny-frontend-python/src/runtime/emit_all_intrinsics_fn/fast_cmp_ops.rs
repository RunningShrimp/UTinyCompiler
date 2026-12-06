use super::*;

pub(super) fn emit_fast_cmp_ops(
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

    // 41a. Shared `__ut_fast_{eq,ne,lt,le,gt,ge}` comparison fast paths: raw VM
    // comparison for non-object operands, dunder-aware helper fallback otherwise.
    let mut reg_fast_cmp = |name: &str, op: DynBinaryOp, slow_helper: &str| {
        let mut fb = FnBuilder::new(name, vec![d, d, d], vec![d], d);
        let slow = fb.new_block();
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
            op,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.bool_ty,
        });
        fb.ret(1);
        fb.switch_to(slow);
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(slow_helper.as_bytes().to_vec()),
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
        reg(name, 3, fb.finish());
    };
    reg_fast_cmp("__ut_fast_eq", DynBinaryOp::Eq, "__utiny_eq");
    reg_fast_cmp("__ut_fast_ne", DynBinaryOp::Ne, "__utiny_ne");
    reg_fast_cmp("__ut_fast_lt", DynBinaryOp::Lt, "__utiny_lt");
    reg_fast_cmp("__ut_fast_le", DynBinaryOp::Le, "__utiny_le");
    reg_fast_cmp("__ut_fast_gt", DynBinaryOp::Gt, "__utiny_gt");
    reg_fast_cmp("__ut_fast_ge", DynBinaryOp::Ge, "__utiny_ge");
}

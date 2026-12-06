use super::*;

pub(super) fn emit_fast_binop_ops(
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

    // 39. Shared `__ut_fast_*` operator/subscript fast paths: raw VM ops for
    // non-object operands with dunder-aware helper fallback (`bmod` = builtins module).
    let mut reg_fast_binop = |name: &str, op: DynBinaryOp, guard_zero: bool, slow_helper: &str| {
        let mut fb = FnBuilder::new(name, vec![d, d, d], vec![d], d);
        let slow = fb.new_block();
        let slow2 = fb.new_block();
        // if tag(a) == 11 -> slow; if tag(b) == 11 -> slow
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
        if guard_zero {
            let ok = fb.new_block();
            fb.emit(InstructionV2::LoadLocal(1));
            fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::BigInt("0".to_owned()),
            });
            fb.emit(InstructionV2::DynBinaryAt {
                op: DynBinaryOp::Eq,
                source: sp.clone(),
            });
            fb.branch(slow, ok);
            fb.switch_to(ok);
        }
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynBinaryAt {
            op,
            source: sp.clone(),
        });
        fb.ret(1);
        // slow path: CallDyn(bmod.helper, [a, b], {})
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
    reg_fast_binop("__ut_fast_add", DynBinaryOp::Add, false, "__utiny_add");
    reg_fast_binop("__ut_fast_sub", DynBinaryOp::Sub, false, "__utiny_sub");
    reg_fast_binop("__ut_fast_mul", DynBinaryOp::Mul, false, "__utiny_mul");
    reg_fast_binop(
        "__ut_fast_truediv",
        DynBinaryOp::TrueDiv,
        true,
        "__utiny_truediv",
    );
    reg_fast_binop(
        "__ut_fast_floordiv",
        DynBinaryOp::FloorDiv,
        true,
        "__utiny_floordiv",
    );
    reg_fast_binop("__ut_fast_mod", DynBinaryOp::Mod, true, "__utiny_mod");
    reg_fast_binop("__ut_fast_pow", DynBinaryOp::Pow, false, "__utiny_pow");
    reg_fast_binop("__ut_fast_shl", DynBinaryOp::Shl, false, "__utiny_shl");
    reg_fast_binop("__ut_fast_shr", DynBinaryOp::Shr, false, "__utiny_shr");
    reg_fast_binop(
        "__ut_fast_bitor",
        DynBinaryOp::BitOr,
        false,
        "__utiny_bitor",
    );
    reg_fast_binop(
        "__ut_fast_bitxor",
        DynBinaryOp::BitXor,
        false,
        "__utiny_bitxor",
    );
    reg_fast_binop(
        "__ut_fast_bitand",
        DynBinaryOp::BitAnd,
        false,
        "__utiny_bitand",
    );
}

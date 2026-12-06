use super::*;

pub(super) fn emit_raw_ops(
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

    // 34. Raw dynamic binary/unary operators required by the `__py_rt` dunder dispatch layer
    // (these bypass any Python-level operator overloading and delegate straight to the VM).
    for (name, op, is_bool) in [
        ("__ut_raw_add", DynBinaryOp::Add, false),
        ("__ut_raw_sub", DynBinaryOp::Sub, false),
        ("__ut_raw_mul", DynBinaryOp::Mul, false),
        ("__ut_raw_bitand", DynBinaryOp::BitAnd, false),
        ("__ut_raw_bitor", DynBinaryOp::BitOr, false),
        ("__ut_raw_bitxor", DynBinaryOp::BitXor, false),
        ("__ut_raw_shl", DynBinaryOp::Shl, false),
        ("__ut_raw_shr", DynBinaryOp::Shr, false),
        ("__ut_raw_ne", DynBinaryOp::Ne, true),
    ] {
        let mut fb = FnBuilder::new(name, vec![d, d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynBinaryAt {
            op,
            source: sp.clone(),
        });
        if is_bool {
            fb.emit(InstructionV2::DynBox {
                from_ty: types.bool_ty,
            });
        }
        fb.ret(1);
        reg(name, 2, fb.finish());
    }
    for (name, op) in [
        ("__ut_raw_neg", DynUnaryOp::Neg),
        ("__ut_raw_pos", DynUnaryOp::Pos),
        ("__ut_raw_bitnot", DynUnaryOp::BitNot),
    ] {
        let mut fb = FnBuilder::new(name, vec![d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op,
            source: sp.clone(),
        });
        fb.ret(1);
        reg(name, 1, fb.finish());
    }
}

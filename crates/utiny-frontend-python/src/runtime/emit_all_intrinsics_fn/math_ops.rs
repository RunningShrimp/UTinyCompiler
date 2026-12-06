use super::*;

pub(super) fn emit_math_ops(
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

    // 18. Math unary intrinsics (f64 -> f64)
    for (name, op) in [
        ("__ut_math_sqrt", StdlibBuiltinOp::MathSqrt),
        ("__ut_math_floor", StdlibBuiltinOp::MathFloor),
        ("__ut_math_ceil", StdlibBuiltinOp::MathCeil),
        ("__ut_math_trunc", StdlibBuiltinOp::MathTrunc),
        ("__ut_math_round", StdlibBuiltinOp::MathRound),
        ("__ut_math_fabs", StdlibBuiltinOp::MathFabs),
        ("__ut_math_sin", StdlibBuiltinOp::MathSin),
        ("__ut_math_cos", StdlibBuiltinOp::MathCos),
        ("__ut_math_tan", StdlibBuiltinOp::MathTan),
        ("__ut_math_log", StdlibBuiltinOp::MathLog),
        ("__ut_math_exp", StdlibBuiltinOp::MathExp),
    ] {
        let mut fb = FnBuilder::new(name, vec![d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnboxAt {
            to_ty: types.f64_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::BuiltinAt {
            op,
            aux_ty: None,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.f64_ty,
        });
        fb.ret(1);
        reg(name, 1, fb.finish());
    }

    // 19. Math binary intrinsics ((f64, f64) -> f64)
    for (name, op) in [
        ("__ut_math_pow", StdlibBuiltinOp::MathPow),
        ("__ut_math_fmod", StdlibBuiltinOp::MathFmod),
        ("__ut_math_atan2", StdlibBuiltinOp::MathAtan2),
    ] {
        let mut fb = FnBuilder::new(name, vec![d, d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnboxAt {
            to_ty: types.f64_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynUnboxAt {
            to_ty: types.f64_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::BuiltinAt {
            op,
            aux_ty: None,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.f64_ty,
        });
        fb.ret(1);
        reg(name, 2, fb.finish());
    }
}

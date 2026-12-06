use super::*;

pub(super) fn emit_conversion_ops(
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

    // 20. __ut_format_f64_prec(x, prec) -> str
    {
        let mut fb = FnBuilder::new("__ut_format_f64_prec", vec![d, d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnboxAt {
            to_ty: types.f64_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynUnboxAt {
            to_ty: types.i32_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::BuiltinAt {
            op: StdlibBuiltinOp::FormatF64Prec,
            aux_ty: None,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.string_ty,
        });
        fb.ret(1);
        reg("__ut_format_f64_prec", 2, fb.finish());
    }

    // 21. __ut_ord(s) -> int (codepoint of first char)
    {
        let mut fb = FnBuilder::new("__ut_ord", vec![d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnboxAt {
            to_ty: types.string_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 0,
        });
        fb.emit(InstructionV2::BuiltinAt {
            op: StdlibBuiltinOp::Utf8DecodeChar,
            aux_ty: None,
            source: sp.clone(),
        });
        // stack: [u32_cp, i64_width]
        fb.emit(InstructionV2::Drop);
        fb.emit(InstructionV2::DynBox {
            from_ty: types.u32_ty,
        });
        fb.ret(1);
        reg("__ut_ord", 1, fb.finish());
    }

    // 22. __ut_chr(n) -> str
    {
        let mut fb = FnBuilder::new("__ut_chr", vec![d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnboxAt {
            to_ty: types.u32_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::BuiltinAt {
            op: StdlibBuiltinOp::Utf8EncodeChar,
            aux_ty: None,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.string_ty,
        });
        fb.ret(1);
        reg("__ut_chr", 1, fb.finish());
    }

    // 23. __ut_parse_f64(s) -> (float, bool)
    {
        let mut fb = FnBuilder::new("__ut_parse_f64", vec![d], vec![d], d);
        let ok_slot = fb.alloc_local(types.bool_ty);
        let val_slot = fb.alloc_local(types.f64_ty);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnboxAt {
            to_ty: types.string_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::BuiltinAt {
            op: StdlibBuiltinOp::ParseF64,
            aux_ty: None,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(ok_slot));
        fb.emit(InstructionV2::StoreLocal(val_slot));
        fb.emit(InstructionV2::LoadLocal(val_slot));
        fb.emit(InstructionV2::DynBox {
            from_ty: types.f64_ty,
        });
        fb.emit(InstructionV2::LoadLocal(ok_slot));
        fb.emit(InstructionV2::DynBox {
            from_ty: types.bool_ty,
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeTuple,
            arity: 2,
            source: sp.clone(),
        });
        fb.ret(1);
        reg("__ut_parse_f64", 1, fb.finish());
    }

    // 24. __ut_float_from_num(n) -> float
    {
        let mut fb = FnBuilder::new("__ut_float_from_num", vec![d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnboxAt {
            to_ty: types.f64_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.f64_ty,
        });
        fb.ret(1);
        reg("__ut_float_from_num", 1, fb.finish());
    }

    // 25. __ut_int_from_float(f) -> int (truncating toward zero)
    {
        let mut fb = FnBuilder::new("__ut_int_from_float", vec![d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnboxAt {
            to_ty: types.f64_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::CastAt {
            from: types.f64_ty,
            to: types.i64_ty,
            mode: CastMode::FloatToIntC11,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.i64_ty,
        });
        fb.ret(1);
        reg("__ut_int_from_float", 1, fb.finish());
    }

    // 26. __ut_complex_make(re, im) -> complex
    {
        let mut fb = FnBuilder::new("__ut_complex_make", vec![d, d], vec![d], d);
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
        fb.emit(InstructionV2::ComplexOpAt {
            ty: types.complex128_ty,
            op: ComplexOp::Make,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.complex128_ty,
        });
        fb.ret(1);
        reg("__ut_complex_make", 2, fb.finish());
    }

    // 27. __ut_complex_real(c) -> float, __ut_complex_imag(c) -> float
    for (name, op) in [
        ("__ut_complex_real", ComplexOp::Real),
        ("__ut_complex_imag", ComplexOp::Imag),
    ] {
        let mut fb = FnBuilder::new(name, vec![d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnboxAt {
            to_ty: types.complex128_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::ComplexOpAt {
            ty: types.complex128_ty,
            op,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.f64_ty,
        });
        fb.ret(1);
        reg(name, 1, fb.finish());
    }
}

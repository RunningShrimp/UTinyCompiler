use super::*;

pub(super) fn emit_object_ops(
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

    // 1. __ut_stdout(s) -> None
    {
        let mut fb = FnBuilder::new("__ut_stdout", vec![d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnboxAt {
            to_ty: types.string_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::BuiltinAt {
            op: StdlibBuiltinOp::WriteStdoutStr,
            aux_ty: None,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::Drop);
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.ret(1);
        reg("__ut_stdout", 1, fb.finish());
    }

    // 2. __ut_stderr(s) -> None
    {
        let mut fb = FnBuilder::new("__ut_stderr", vec![d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnboxAt {
            to_ty: types.string_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::BuiltinAt {
            op: StdlibBuiltinOp::WriteStderrStr,
            aux_ty: None,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::Drop);
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.ret(1);
        reg("__ut_stderr", 1, fb.finish());
    }

    // 3. __ut_type_tag(v) -> int (0..12)
    {
        let mut fb = FnBuilder::new("__ut_type_tag", vec![d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.i32_ty,
        });
        fb.ret(1);
        reg("__ut_type_tag", 1, fb.finish());
    }

    // 4. __ut_dyn_len(v) -> int
    {
        let mut fb = FnBuilder::new("__ut_dyn_len", vec![d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Len,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.i64_ty,
        });
        fb.ret(1);
        reg("__ut_dyn_len", 1, fb.finish());
    }

    // 5. __ut_dyn_str(v) -> str
    {
        let mut fb = FnBuilder::new("__ut_dyn_str", vec![d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::ToStr,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.string_ty,
        });
        fb.ret(1);
        reg("__ut_dyn_str", 1, fb.finish());
    }

    // 6. __ut_dyn_repr(v) -> str
    {
        let mut fb = FnBuilder::new("__ut_dyn_repr", vec![d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Repr,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.string_ty,
        });
        fb.ret(1);
        reg("__ut_dyn_repr", 1, fb.finish());
    }

    // 7. __ut_dyn_truthy(v) -> bool
    {
        let mut fb = FnBuilder::new("__ut_dyn_truthy", vec![d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Truthy,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.bool_ty,
        });
        fb.ret(1);
        reg("__ut_dyn_truthy", 1, fb.finish());
    }

    // 8. __ut_obj_cid(v) -> int (-1 if not object)
    {
        let mut fb = FnBuilder::new("__ut_obj_cid", vec![d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjClassId,
            arity: 1,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.i64_ty,
        });
        fb.ret(1);
        reg("__ut_obj_cid", 1, fb.finish());
    }

    // 9. __ut_obj_attrs(v) -> dict
    {
        let mut fb = FnBuilder::new("__ut_obj_attrs", vec![d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjAttrsDict,
            arity: 1,
            source: sp.clone(),
        });
        fb.ret(1);
        reg("__ut_obj_attrs", 1, fb.finish());
    }

    // 10. __ut_obj_hasattr(obj, k) -> bool
    {
        let mut fb = FnBuilder::new("__ut_obj_hasattr", vec![d, d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjHasAttr,
            arity: 2,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.bool_ty,
        });
        fb.ret(1);
        reg("__ut_obj_hasattr", 2, fb.finish());
    }

    // 11. __ut_obj_getattr(obj, k) -> val
    {
        let mut fb = FnBuilder::new("__ut_obj_getattr", vec![d, d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjGetAttr,
            arity: 2,
            source: sp.clone(),
        });
        fb.ret(1);
        reg("__ut_obj_getattr", 2, fb.finish());
    }

    // 12. __ut_obj_setattr(obj, k, v) -> None
    {
        let mut fb = FnBuilder::new("__ut_obj_setattr", vec![d, d, d], vec![d], d);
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
        reg("__ut_obj_setattr", 3, fb.finish());
    }

    // 13. __ut_obj_delattr(obj, k) -> None
    {
        let mut fb = FnBuilder::new("__ut_obj_delattr", vec![d, d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjDelAttr,
            arity: 2,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.ret(1);
        reg("__ut_obj_delattr", 2, fb.finish());
    }

    // 14. __ut_call_dyn(fn, args_list, kwargs_dict) -> DynValue
    {
        let mut fb = FnBuilder::new("__ut_call_dyn", vec![d, d, d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::CallDyn,
            arity: 2,
            source: sp.clone(),
        });
        fb.ret(1);
        reg("__ut_call_dyn", 3, fb.finish());
    }

    // 15. __ut_throw(exc_obj) -> DynValue (never returns)
    {
        let mut fb = FnBuilder::new("__ut_throw", vec![d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::ThrowAt {
            exc_ty: d,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.ret(1);
        reg("__ut_throw", 1, fb.finish());
    }
}

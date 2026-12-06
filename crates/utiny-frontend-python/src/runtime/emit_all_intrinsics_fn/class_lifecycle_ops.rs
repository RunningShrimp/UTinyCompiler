use super::*;

pub(super) fn emit_class_lifecycle_ops(
    _types: &PyIrTypes,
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

    // 32. __ut_make_class_obj(cid) -> Object(CID_TYPE)
    {
        let mut fb = FnBuilder::new("__ut_make_class_obj", vec![], vec![d], d);
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeObject { class_id: CID_TYPE },
            arity: 0,
            source: sp.clone(),
        });
        fb.ret(1);
        reg("__ut_make_class_obj", 0, fb.finish());
    }

    // 33. __ut_make_builtin_obj_helpers for internal objects
    for (name, cid) in [
        ("__ut_new_bound_method", CID_BOUND_METHOD),
        ("__ut_new_staticmethod", CID_STATIC_METHOD),
        ("__ut_new_classmethod", CID_CLASS_METHOD),
        ("__ut_new_property", CID_PROPERTY),
        ("__ut_new_super", CID_SUPER),
        ("__ut_new_range", CID_RANGE),
        ("__ut_new_seq_iter", CID_SEQ_ITER),
        ("__ut_new_module", CID_MODULE),
        ("__ut_new_slice", CID_SLICE),
        ("__ut_new_frozenset", CID_FROZENSET),
        ("__ut_new_not_impl", CID_NOT_IMPLEMENTED_TYPE),
        ("__ut_new_ellipsis", CID_ELLIPSIS_TYPE),
        ("__ut_new_generator", CID_GENERATOR),
    ] {
        let mut fb = FnBuilder::new(name, vec![], vec![d], d);
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeObject { class_id: cid },
            arity: 0,
            source: sp.clone(),
        });
        fb.ret(1);
        reg(name, 0, fb.finish());
    }
}

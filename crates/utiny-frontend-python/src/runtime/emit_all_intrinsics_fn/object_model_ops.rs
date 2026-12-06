use super::*;

pub(super) fn emit_object_model_ops(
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

    // 35. __ut_make_empty_set() -> set, __ut_make_plain_object() -> object
    {
        let mut fb = FnBuilder::new("__ut_make_empty_set", vec![], vec![d], d);
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeSet,
            arity: 0,
            source: sp.clone(),
        });
        fb.ret(1);
        reg("__ut_make_empty_set", 0, fb.finish());
    }
    {
        let mut fb = FnBuilder::new("__ut_make_plain_object", vec![], vec![d], d);
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeObject {
                class_id: CID_OBJECT,
            },
            arity: 0,
            source: sp.clone(),
        });
        fb.ret(1);
        reg("__ut_make_plain_object", 0, fb.finish());
    }

    // 36. Parameterized internal object makers: build Object(cid) and install attribute slots.
    let mut reg_maker =
        |name: &str, cid: u32, params: &[&str], extra_attrs: &[(&str, DynLiteral)]| {
            let arity = params.len();
            let mut fb = FnBuilder::new(name, vec![d; arity], vec![d], d);
            let obj_slot = fb.alloc_local(d);
            fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::MakeObject { class_id: cid },
                arity: 0,
                source: sp.clone(),
            });
            fb.emit(InstructionV2::StoreLocal(obj_slot));
            for (i, attr) in params.iter().enumerate() {
                fb.emit(InstructionV2::LoadLocal(obj_slot));
                fb.emit(InstructionV2::DynConst {
                    lit: DynLiteral::Str(attr.as_bytes().to_vec()),
                });
                fb.emit(InstructionV2::LoadLocal(i));
                fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::ObjSetAttr,
                    arity: 3,
                    source: sp.clone(),
                });
            }
            for (attr, lit) in extra_attrs {
                fb.emit(InstructionV2::LoadLocal(obj_slot));
                fb.emit(InstructionV2::DynConst {
                    lit: DynLiteral::Str(attr.as_bytes().to_vec()),
                });
                fb.emit(InstructionV2::DynConst { lit: lit.clone() });
                fb.emit(InstructionV2::DynContainerAt {
                    op: DynContainerOp::ObjSetAttr,
                    arity: 3,
                    source: sp.clone(),
                });
            }
            fb.emit(InstructionV2::LoadLocal(obj_slot));
            fb.ret(1);
            reg(name, arity, fb.finish());
        };

    reg_maker(
        "__ut_make_property",
        CID_PROPERTY,
        &["fget", "fset", "fdel"],
        &[],
    );
    reg_maker(
        "__ut_make_staticmethod",
        CID_STATIC_METHOD,
        &["sm_func"],
        &[],
    );
    reg_maker("__ut_make_classmethod", CID_CLASS_METHOD, &["cm_func"], &[]);
    reg_maker(
        "__ut_make_super",
        CID_SUPER,
        &["__thisclass__", "__self__"],
        &[],
    );
    reg_maker(
        "__ut_make_bound_method",
        CID_BOUND_METHOD,
        &["im_func", "im_self"],
        &[],
    );
    reg_maker(
        "__ut_make_seq_iter",
        CID_SEQ_ITER,
        &["seq"],
        &[("idx", DynLiteral::BigInt("0".to_owned()))],
    );
    reg_maker(
        "__ut_make_generator",
        CID_GENERATOR,
        &["__step__"],
        &[("__state__", DynLiteral::BigInt("0".to_owned()))],
    );
    reg_maker(
        "__ut_make_slice",
        CID_SLICE,
        &["start", "stop", "step"],
        &[],
    );

    // 37. __ut_raise_packet(exc, display_str) -> ! (throws structured exception packet)
    {
        let mut fb = FnBuilder::new("__ut_raise_packet", vec![d, d], vec![d], d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynUnboxAt {
            to_ty: types.string_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::MakeStruct {
            ty: types.exc_packet_ty,
        });
        fb.emit(InstructionV2::ThrowAt {
            exc_ty: types.exc_packet_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.ret(1);
        reg("__ut_raise_packet", 2, fb.finish());
    }
}

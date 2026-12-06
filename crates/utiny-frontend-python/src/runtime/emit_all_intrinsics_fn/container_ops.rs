use super::*;

pub(super) fn emit_container_ops(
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

    // 16. Container ops (two macro-style local helpers sharing the `reg` sink by scope)
    macro_rules! reg_container_void {
        ($name:expr, $arity:expr, $op:expr) => {{
            let arity = $arity;
            let mut fb = FnBuilder::new($name, vec![d; arity], vec![d], d);
            for i in 0..arity {
                fb.emit(InstructionV2::LoadLocal(i));
            }
            fb.emit(InstructionV2::DynContainerAt {
                op: $op,
                arity,
                source: sp.clone(),
            });
            fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Null,
            });
            fb.ret(1);
            reg($name, arity, fb.finish());
        }};
    }
    macro_rules! reg_container_ret {
        ($name:expr, $arity:expr, $op:expr) => {{
            let arity = $arity;
            let mut fb = FnBuilder::new($name, vec![d; arity], vec![d], d);
            for i in 0..arity {
                fb.emit(InstructionV2::LoadLocal(i));
            }
            fb.emit(InstructionV2::DynContainerAt {
                op: $op,
                arity,
                source: sp.clone(),
            });
            fb.ret(1);
            reg($name, arity, fb.finish());
        }};
    }

    reg_container_void!("__ut_list_push", 2, DynContainerOp::ListPush);
    reg_container_ret!("__ut_list_pop", 1, DynContainerOp::ListPop);
    reg_container_void!("__ut_list_extend", 2, DynContainerOp::ListExtend);
    reg_container_void!("__ut_list_insert", 3, DynContainerOp::ListInsert);
    reg_container_void!("__ut_list_remove", 2, DynContainerOp::ListRemove);
    reg_container_void!("__ut_list_reverse", 1, DynContainerOp::ListReverse);
    reg_container_void!("__ut_list_sort", 1, DynContainerOp::ListSort);
    reg_container_ret!("__ut_slice_get", 4, DynContainerOp::SliceGet);
    reg_container_void!("__ut_slice_set", 5, DynContainerOp::SliceSet);
    reg_container_void!("__ut_set_item", 3, DynContainerOp::SetItem);
    reg_container_void!("__ut_del_item", 2, DynContainerOp::DelItem);
    reg_container_ret!("__ut_dict_keys", 1, DynContainerOp::DictKeys);
    reg_container_ret!("__ut_dict_values", 1, DynContainerOp::DictValues);
    reg_container_ret!("__ut_dict_items", 1, DynContainerOp::DictItems);
    reg_container_ret!("__ut_dict_get", 3, DynContainerOp::DictGetDefault);
    reg_container_ret!("__ut_dict_pop", 3, DynContainerOp::DictPop);
    reg_container_void!("__ut_dict_update", 2, DynContainerOp::DictUpdate);
    reg_container_void!("__ut_set_add", 2, DynContainerOp::SetAdd);
    reg_container_void!("__ut_set_discard", 2, DynContainerOp::SetDiscard);
    reg_container_ret!("__ut_set_union", 2, DynContainerOp::SetUnion);
    reg_container_ret!("__ut_set_inter", 2, DynContainerOp::SetInter);
    reg_container_ret!("__ut_set_diff", 2, DynContainerOp::SetDiff);

    // 17. __ut_raw_getitem(container, key), __ut_raw_contains(item, container), __ut_raw_eq(a, b), __ut_raw_lt(a, b)
    for (name, op, is_bool) in [
        ("__ut_raw_getitem", DynBinaryOp::GetItem, false),
        ("__ut_raw_contains", DynBinaryOp::Contains, true),
        ("__ut_raw_eq", DynBinaryOp::Eq, true),
        ("__ut_raw_lt", DynBinaryOp::Lt, true),
        ("__ut_raw_le", DynBinaryOp::Le, true),
        ("__ut_raw_gt", DynBinaryOp::Gt, true),
        ("__ut_raw_ge", DynBinaryOp::Ge, true),
        ("__ut_raw_is", DynBinaryOp::Is, true),
        ("__ut_raw_pow", DynBinaryOp::Pow, false),
        ("__ut_raw_truediv", DynBinaryOp::TrueDiv, false),
        ("__ut_raw_floordiv", DynBinaryOp::FloorDiv, false),
        ("__ut_raw_mod", DynBinaryOp::Mod, false),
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
}

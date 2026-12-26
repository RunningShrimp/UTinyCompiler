//! Low-level IR v2 runtime builder, built-in class IDs, and atomic compiler intrinsics (`__ut_*`)
//! for `py3/0.1` (`SPEC-PY-001`, `ADR-017 §2.2-2.3`).

use std::collections::BTreeMap;
use utiny_base::diagnostic::SourceSpan;
use utiny_ir::v2::{
    BlockIrV2, CastMode, CompareOpV2, ComplexOp, DynBinaryOp, DynContainerOp, DynLiteral,
    DynUnaryOp, FunctionIrV2, InstructionV2, IntOp, NominalId, OverflowMode, StdlibBuiltinOp,
    StructFieldDef, TerminatorV2, TypeId, TypeKind, TypeTable,
};

// --- cid_object ---
// ============================================================================
// Fixed deterministic Class IDs for built-in Python types, exceptions & internals
// ============================================================================
pub const CID_OBJECT: u32 = 0;

pub const CID_TYPE: u32 = 1;

pub const CID_BASE_EXCEPTION: u32 = 2;

pub const CID_EXCEPTION: u32 = 3;

pub const CID_VALUE_ERROR: u32 = 4;

pub const CID_TYPE_ERROR: u32 = 5;

pub const CID_KEY_ERROR: u32 = 6;

pub const CID_INDEX_ERROR: u32 = 7;

pub const CID_ZERO_DIV_ERROR: u32 = 8;

pub const CID_ATTR_ERROR: u32 = 9;

pub const CID_STOP_ITERATION: u32 = 10;

pub const CID_RUNTIME_ERROR: u32 = 11;

pub const CID_ASSERTION_ERROR: u32 = 12;

pub const CID_NOT_IMPLEMENTED_ERROR: u32 = 13;

pub const CID_OVERFLOW_ERROR: u32 = 14;

pub const CID_NAME_ERROR: u32 = 15;

pub const CID_UNBOUND_LOCAL_ERROR: u32 = 16;

pub const CID_LOOKUP_ERROR: u32 = 17;

pub const CID_ARITHMETIC_ERROR: u32 = 18;

pub const CID_RECURSION_ERROR: u32 = 19;

pub const CID_IMPORT_ERROR: u32 = 20;

pub const CID_MODULE_NOT_FOUND_ERROR: u32 = 21;

pub const CID_SYNTAX_ERROR: u32 = 22;

pub const CID_JSON_DECODE_ERROR: u32 = 23;

pub const CID_GENERATOR: u32 = 24;

pub const CID_BOUND_METHOD: u32 = 25;

pub const CID_STATIC_METHOD: u32 = 26;

pub const CID_CLASS_METHOD: u32 = 27;

pub const CID_PROPERTY: u32 = 28;

pub const CID_SUPER: u32 = 29;

pub const CID_RANGE: u32 = 30;

pub const CID_SEQ_ITER: u32 = 31;

pub const CID_MODULE: u32 = 32;

pub const CID_SLICE: u32 = 33;

pub const CID_INT: u32 = 34;

pub const CID_FLOAT: u32 = 35;

pub const CID_BOOL: u32 = 36;

pub const CID_COMPLEX: u32 = 37;

pub const CID_STR: u32 = 38;

pub const CID_BYTES: u32 = 39;

pub const CID_LIST: u32 = 40;

pub const CID_TUPLE: u32 = 41;

pub const CID_DICT: u32 = 42;

pub const CID_SET: u32 = 43;

pub const CID_FROZENSET: u32 = 44;

pub const CID_NONE_TYPE: u32 = 45;

pub const CID_NOT_IMPLEMENTED_TYPE: u32 = 46;

pub const CID_ELLIPSIS_TYPE: u32 = 47;

pub const CID_FIRST_USER_CLASS: u32 = 100;

/// Built-in class descriptors `(cid, name, base_cids)` in initialization order.
pub const BUILTIN_CLASSES: &[(u32, &str, &[u32])] = &[
    (CID_OBJECT, "object", &[]),
    (CID_TYPE, "type", &[CID_OBJECT]),
    (CID_BASE_EXCEPTION, "BaseException", &[CID_OBJECT]),
    (CID_EXCEPTION, "Exception", &[CID_BASE_EXCEPTION]),
    (CID_ARITHMETIC_ERROR, "ArithmeticError", &[CID_EXCEPTION]),
    (CID_LOOKUP_ERROR, "LookupError", &[CID_EXCEPTION]),
    (CID_VALUE_ERROR, "ValueError", &[CID_EXCEPTION]),
    (CID_TYPE_ERROR, "TypeError", &[CID_EXCEPTION]),
    (CID_KEY_ERROR, "KeyError", &[CID_LOOKUP_ERROR]),
    (CID_INDEX_ERROR, "IndexError", &[CID_LOOKUP_ERROR]),
    (
        CID_ZERO_DIV_ERROR,
        "ZeroDivisionError",
        &[CID_ARITHMETIC_ERROR],
    ),
    (CID_ATTR_ERROR, "AttributeError", &[CID_EXCEPTION]),
    (CID_STOP_ITERATION, "StopIteration", &[CID_EXCEPTION]),
    (CID_RUNTIME_ERROR, "RuntimeError", &[CID_EXCEPTION]),
    (CID_ASSERTION_ERROR, "AssertionError", &[CID_EXCEPTION]),
    (
        CID_NOT_IMPLEMENTED_ERROR,
        "NotImplementedError",
        &[CID_RUNTIME_ERROR],
    ),
    (CID_OVERFLOW_ERROR, "OverflowError", &[CID_ARITHMETIC_ERROR]),
    (CID_NAME_ERROR, "NameError", &[CID_EXCEPTION]),
    (
        CID_UNBOUND_LOCAL_ERROR,
        "UnboundLocalError",
        &[CID_NAME_ERROR],
    ),
    (CID_RECURSION_ERROR, "RecursionError", &[CID_RUNTIME_ERROR]),
    (CID_IMPORT_ERROR, "ImportError", &[CID_EXCEPTION]),
    (
        CID_MODULE_NOT_FOUND_ERROR,
        "ModuleNotFoundError",
        &[CID_IMPORT_ERROR],
    ),
    (CID_SYNTAX_ERROR, "SyntaxError", &[CID_EXCEPTION]),
    (CID_JSON_DECODE_ERROR, "JSONDecodeError", &[CID_VALUE_ERROR]),
    (CID_GENERATOR, "generator", &[CID_OBJECT]),
    (CID_BOUND_METHOD, "method", &[CID_OBJECT]),
    (CID_STATIC_METHOD, "staticmethod", &[CID_OBJECT]),
    (CID_CLASS_METHOD, "classmethod", &[CID_OBJECT]),
    (CID_PROPERTY, "property", &[CID_OBJECT]),
    (CID_SUPER, "super", &[CID_OBJECT]),
    (CID_RANGE, "range", &[CID_OBJECT]),
    (CID_SEQ_ITER, "iterator", &[CID_OBJECT]),
    (CID_MODULE, "module", &[CID_OBJECT]),
    (CID_SLICE, "slice", &[CID_OBJECT]),
    (CID_INT, "int", &[CID_OBJECT]),
    (CID_BOOL, "bool", &[CID_INT]),
    (CID_FLOAT, "float", &[CID_OBJECT]),
    (CID_COMPLEX, "complex", &[CID_OBJECT]),
    (CID_STR, "str", &[CID_OBJECT]),
    (CID_BYTES, "bytes", &[CID_OBJECT]),
    (CID_LIST, "list", &[CID_OBJECT]),
    (CID_TUPLE, "tuple", &[CID_OBJECT]),
    (CID_DICT, "dict", &[CID_OBJECT]),
    (CID_SET, "set", &[CID_OBJECT]),
    (CID_FROZENSET, "frozenset", &[CID_OBJECT]),
    (CID_NONE_TYPE, "NoneType", &[CID_OBJECT]),
    (
        CID_NOT_IMPLEMENTED_TYPE,
        "NotImplementedType",
        &[CID_OBJECT],
    ),
    (CID_ELLIPSIS_TYPE, "ellipsis", &[CID_OBJECT]),
];

/// Canonical IR v2 type handles shared across the entire Python program.
#[derive(Debug, Clone, Copy)]
pub struct PyIrTypes {
    pub unit: TypeId,
    pub bool_ty: TypeId,
    pub u8_ty: TypeId,
    pub i32_ty: TypeId,
    pub u32_ty: TypeId,
    pub i64_ty: TypeId,
    pub f64_ty: TypeId,
    pub complex128_ty: TypeId,
    pub string_ty: TypeId,
    pub dyn_ty: TypeId,
    pub ptr_dyn_ty: TypeId,
    pub u8_slice_ty: TypeId,
    /// `(args: DynValue, kwargs: DynValue) -> DynValue` non-closure function pointer.
    pub fn_plain_ty: TypeId,
    /// `(args: DynValue, kwargs: DynValue) -> DynValue` closure-capable function pointer.
    pub fn_closure_ty: TypeId,
    /// `(gen_obj: DynValue, send_val: DynValue) -> DynValue` non-closure function pointer.
    pub fn_gen_step_ty: TypeId,
    /// Structured exception packet `{exc: DynValue, display: String}` thrown across the VM.
    pub exc_packet_ty: TypeId,
}

impl PyIrTypes {
    /// Interns a closure environment struct type `{f0: *Dyn, ..., fN: *Dyn}` with `n` cell fields.
    pub fn env_struct_ty(table: &mut TypeTable, n_cells: usize) -> TypeId {
        let dyn_ty = table.intern(TypeKind::DynValue);
        let ptr_dyn = table.intern(TypeKind::Pointer {
            target: dyn_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let fields: Vec<StructFieldDef> = (0..n_cells)
            .map(|i| StructFieldDef {
                name: format!("f{i}"),
                ty: ptr_dyn,
                byte_offset: (i as u64) * 8,
                bitfield: None,
                embedded: false,
            })
            .collect();
        table.intern(TypeKind::Struct {
            nominal_id: NominalId {
                profile: "py3/0.1".to_owned(),
                file: "<env>".to_owned(),
                name: format!("py_env_{n_cells}"),
                def_digest: "py3.env.v1".to_owned(),
            },
            fields,
            size: (n_cells as u64) * 8,
            align: 8,
            has_flex_array: false,
        })
    }

    /// Pointer type to a closure environment struct with `n` cell fields.
    pub fn env_ptr_ty(table: &mut TypeTable, n_cells: usize) -> TypeId {
        let st = Self::env_struct_ty(table, n_cells);
        table.intern(TypeKind::Pointer {
            target: st,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        })
    }
}

// --- emit_all_intrinsics_fn ---
/// Emits all atomic `__ut_*` IR v2 intrinsics into `functions` and returns their lookup table.
pub fn emit_all_intrinsics(types: &PyIrTypes, functions: &mut Vec<FunctionIrV2>) -> IntrinsicTable {
    let mut tbl = IntrinsicTable::default();
    let d = types.dyn_ty;
    let sp = rt_span();

    emit_object_ops(types, functions, &mut tbl, d, &sp);
    emit_container_ops(types, functions, &mut tbl, d, &sp);
    emit_math_ops(types, functions, &mut tbl, d, &sp);
    emit_conversion_ops(types, functions, &mut tbl, d, &sp);
    emit_sequence_ops(types, functions, &mut tbl, d, &sp);
    emit_bytes_ops(types, functions, &mut tbl, d, &sp);
    emit_text_ops(types, functions, &mut tbl, d, &sp);
    emit_class_lifecycle_ops(types, functions, &mut tbl, d, &sp);
    emit_raw_ops(types, functions, &mut tbl, d, &sp);
    emit_object_model_ops(types, functions, &mut tbl, d, &sp);
    emit_fast_binop_ops(types, functions, &mut tbl, d, &sp);
    emit_fast_getitem(types, functions, &mut tbl, d, &sp);
    emit_fast_cmp_ops(types, functions, &mut tbl, d, &sp);
    emit_fast_getattr(types, functions, &mut tbl, d, &sp);
    emit_fast_call_method(types, functions, &mut tbl, d, &sp);
    emit_fast_setattr(types, functions, &mut tbl, d, &sp);
    emit_fast_iadd(types, functions, &mut tbl, d, &sp);
    emit_fast_setitem(types, functions, &mut tbl, d, &sp);

    // 45. Emit class allocator functions `(args, kwargs) -> Object(cid)` for all built-in classes
    for &(cid, _, _) in BUILTIN_CLASSES {
        let fn_idx = emit_class_allocator(types, functions, cid);
        tbl.class_allocs.insert(cid, fn_idx);
    }

    tbl
}

// --- bytes_ops ---
fn emit_bytes_ops(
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

    // 29. __ut_str_to_bytes(s) -> bytes, __ut_bytes_to_str(b) -> str
    {
        let mut fb = FnBuilder::new("__ut_bytes_to_str", vec![d], vec![d], d);
        let len_slot = fb.alloc_local(types.i64_ty);
        let idx_slot = fb.alloc_local(types.i64_ty);
        let slice_slot = fb.alloc_local(types.u8_slice_ty);
        let head = fb.new_block();
        let body = fb.new_block();
        let done = fb.new_block();

        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Len,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(len_slot));
        fb.emit(InstructionV2::LoadLocal(len_slot));
        fb.emit(InstructionV2::SliceMakeAt {
            slice_ty: types.u8_slice_ty,
            has_cap: false,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(slice_slot));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 0,
        });
        fb.emit(InstructionV2::StoreLocal(idx_slot));
        fb.jump(head);

        fb.switch_to(head);
        fb.emit(InstructionV2::LoadLocal(idx_slot));
        fb.emit(InstructionV2::LoadLocal(len_slot));
        fb.emit(InstructionV2::CompareAt {
            ty: types.i64_ty,
            op: CompareOpV2::Lt,
            source: sp.clone(),
        });
        fb.branch(body, done);

        fb.switch_to(body);
        fb.emit(InstructionV2::LoadLocal(slice_slot));
        fb.emit(InstructionV2::LoadLocal(idx_slot));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(idx_slot));
        fb.emit(InstructionV2::DynBox {
            from_ty: types.i64_ty,
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynUnboxAt {
            to_ty: types.u8_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::SliceSetAt {
            slice_ty: types.u8_slice_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(idx_slot));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 1,
        });
        fb.emit(InstructionV2::IntOpAt {
            ty: types.i64_ty,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(idx_slot));
        fb.jump(head);

        fb.switch_to(done);
        fb.emit(InstructionV2::LoadLocal(slice_slot));
        fb.emit(InstructionV2::CastAt {
            from: types.u8_slice_ty,
            to: types.string_ty,
            mode: CastMode::BytesToString,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.string_ty,
        });
        fb.ret(1);
        reg("__ut_bytes_to_str", 1, fb.finish());
    }
}

// --- class_lifecycle_ops ---
fn emit_class_lifecycle_ops(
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

// --- container_ops ---
fn emit_container_ops(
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

// --- conversion_ops ---
fn emit_conversion_ops(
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

// --- fast_binop_ops ---
fn emit_fast_binop_ops(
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

// --- fast_call_method ---
fn emit_fast_call_method(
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

    // 41c. __ut_fast_call_method(obj, name, args, kwargs, bmod): method-call fast
    // path. Resolves the callee inline (instance-dict hit -> direct call; class
    // MRO walk -> plain function called with `obj` prepended; primitive-method
    // table -> same) so no bound-method object or Python-level getattr is needed.
    // Anything with descriptor semantics (property/static/class methods, super,
    // class objects, misses) delegates to `__utiny_call_method_slow`.
    {
        let mut fb = FnBuilder::new("__ut_fast_call_method", vec![d, d, d, d, d], vec![d], d);
        let slow = fb.new_block();
        let prim_blk = fb.new_block();
        // tag(obj) == 11 -> object path; else prim table path.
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
        let obj_blk = fb.new_block();
        fb.branch(obj_blk, prim_blk);
        // ---- object path ----
        fb.switch_to(obj_blk);
        let cid = fb.alloc_local(types.i64_ty);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjClassId,
            arity: 1,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(cid));
        // cid in {1, 28, 29} (class/property/super) -> slow
        let cid_ok = fb.new_block();
        let c2 = fb.new_block();
        let c3 = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(cid));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 1,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i64_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(slow, c2);
        fb.switch_to(c2);
        fb.emit(InstructionV2::LoadLocal(cid));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 28,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i64_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(slow, c3);
        fb.switch_to(c3);
        fb.emit(InstructionV2::LoadLocal(cid));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 29,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i64_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(slow, cid_ok);
        fb.switch_to(cid_ok);
        // instance-dict probe: hit -> call value directly (no self)
        let probe = fb.alloc_local(d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjAttrsDict,
            arity: 1,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::DictGetDefault,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(probe));
        let mro_walk = fb.new_block();
        let call_probe = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(probe));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Is,
            source: sp.clone(),
        });
        fb.branch(mro_walk, call_probe);
        fb.switch_to(call_probe);
        // Only plain functions can be called directly; classes, partial objects,
        // and other callables need the full helper (e.g. `mod.Class(...)`).
        fb.emit(InstructionV2::LoadLocal(probe));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 12,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let probe_fn = fb.new_block();
        fb.branch(probe_fn, slow);
        fb.switch_to(probe_fn);
        fb.emit(InstructionV2::LoadLocal(probe));
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::LoadLocal(3));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::CallDyn,
            arity: 2,
            source: sp.clone(),
        });
        fb.ret(1);
        emit_fast_call_method_mro(&mut fb, types, d, sp, slow, mro_walk, cid);
        emit_fast_call_method_prim(&mut fb, types, d, sp, slow, prim_blk);
        emit_fast_call_method_slow(&mut fb, sp, slow);
        reg("__ut_fast_call_method", 5, fb.finish());
    }
}

// --- mro ---
#[allow(clippy::too_many_arguments)]
fn emit_fast_call_method_mro(
    fb: &mut FnBuilder,
    types: &PyIrTypes,
    d: TypeId,
    sp: &SourceSpan,
    slow: usize,
    mro_walk: usize,
    cid: usize,
) {
    // MRO walk for a class-level plain function.
    fb.switch_to(mro_walk);
    let cls = fb.alloc_local(d);
    let mro = fb.alloc_local(d);
    let mlen = fb.alloc_local(d);
    let idx = fb.alloc_local(d);
    fb.emit(InstructionV2::LoadLocal(4));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(b"_class_registry".to_vec()),
    });
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjGetAttr,
        arity: 2,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::LoadLocal(cid));
    fb.emit(InstructionV2::DynBox {
        from_ty: types.i64_ty,
    });
    fb.emit(InstructionV2::DynBinaryAt {
        op: DynBinaryOp::GetItem,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(cls));
    fb.emit(InstructionV2::LoadLocal(cls));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(b"__mro__".to_vec()),
    });
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjGetAttr,
        arity: 2,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(mro));
    fb.emit(InstructionV2::LoadLocal(mro));
    fb.emit(InstructionV2::DynUnaryAt {
        op: DynUnaryOp::Len,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::DynBox {
        from_ty: types.i64_ty,
    });
    fb.emit(InstructionV2::StoreLocal(mlen));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::BigInt("0".to_owned()),
    });
    fb.emit(InstructionV2::StoreLocal(idx));
    let loop_blk = fb.new_block();
    let body_blk = fb.new_block();
    fb.jump(loop_blk);
    fb.switch_to(loop_blk);
    fb.emit(InstructionV2::LoadLocal(idx));
    fb.emit(InstructionV2::LoadLocal(mlen));
    fb.emit(InstructionV2::DynBinaryAt {
        op: DynBinaryOp::Lt,
        source: sp.clone(),
    });
    fb.branch(body_blk, slow);
    fb.switch_to(body_blk);
    let cand = fb.alloc_local(d);
    fb.emit(InstructionV2::LoadLocal(mro));
    fb.emit(InstructionV2::LoadLocal(idx));
    fb.emit(InstructionV2::DynBinaryAt {
        op: DynBinaryOp::GetItem,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(cand));
    let next_blk = fb.new_block();
    fb.emit(InstructionV2::LoadLocal(cand));
    fb.emit(InstructionV2::LoadLocal(1));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjHasAttr,
        arity: 2,
        source: sp.clone(),
    });
    let hit_blk = fb.new_block();
    fb.branch(hit_blk, next_blk);
    fb.switch_to(hit_blk);
    // v = cand.name; must be a plain function (tag 12) else slow.
    fb.emit(InstructionV2::LoadLocal(cand));
    fb.emit(InstructionV2::LoadLocal(1));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjGetAttr,
        arity: 2,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(cand));
    fb.emit(InstructionV2::LoadLocal(cand));
    fb.emit(InstructionV2::DynUnaryAt {
        op: DynUnaryOp::TypeTag,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::ConstInt {
        ty: types.i32_ty,
        bits: 12,
    });
    fb.emit(InstructionV2::CompareAt {
        ty: types.i32_ty,
        op: CompareOpV2::Eq,
        source: sp.clone(),
    });
    let call_fn = fb.new_block();
    fb.branch(call_fn, slow);
    fb.switch_to(call_fn);
    // na = [obj]; ListExtend(na, args); CallDyn(v, na, kwargs)
    let na = fb.alloc_local(d);
    fb.emit(InstructionV2::LoadLocal(0));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeList,
        arity: 1,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(na));
    fb.emit(InstructionV2::LoadLocal(na));
    fb.emit(InstructionV2::LoadLocal(2));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ListExtend,
        arity: 2,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::LoadLocal(cand));
    fb.emit(InstructionV2::LoadLocal(na));
    fb.emit(InstructionV2::LoadLocal(3));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::CallDyn,
        arity: 2,
        source: sp.clone(),
    });
    fb.ret(1);
    fb.switch_to(next_blk);
    fb.emit(InstructionV2::LoadLocal(idx));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::BigInt("1".to_owned()),
    });
    fb.emit(InstructionV2::DynBinaryAt {
        op: DynBinaryOp::Add,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(idx));
    fb.jump(loop_blk);
}

// --- prim ---
#[allow(clippy::too_many_arguments)]
fn emit_fast_call_method_prim(
    fb: &mut FnBuilder,
    types: &PyIrTypes,
    d: TypeId,
    sp: &SourceSpan,
    slow: usize,
    prim_blk: usize,
) {
    // ---- primitive path: _PRIM_METHODS[tag][name] with obj prepended ----
    fb.switch_to(prim_blk);
    let tbl = fb.alloc_local(d);
    fb.emit(InstructionV2::LoadLocal(4));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(b"_PRIM_METHODS".to_vec()),
    });
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjGetAttr,
        arity: 2,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::LoadLocal(0));
    fb.emit(InstructionV2::DynUnaryAt {
        op: DynUnaryOp::TypeTag,
        source: sp.clone(),
    });
    let tag_box = fb.alloc_local(types.i32_ty);
    fb.emit(InstructionV2::StoreLocal(tag_box));
    fb.emit(InstructionV2::LoadLocal(tag_box));
    fb.emit(InstructionV2::DynBox {
        from_ty: types.i32_ty,
    });
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Null,
    });
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::DictGetDefault,
        arity: 3,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(tbl));
    fb.emit(InstructionV2::LoadLocal(tbl));
    fb.emit(InstructionV2::DynUnaryAt {
        op: DynUnaryOp::TypeTag,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::ConstInt {
        ty: types.i32_ty,
        bits: 9,
    });
    fb.emit(InstructionV2::CompareAt {
        ty: types.i32_ty,
        op: CompareOpV2::Eq,
        source: sp.clone(),
    });
    let tbl_ok = fb.new_block();
    fb.branch(tbl_ok, slow);
    fb.switch_to(tbl_ok);
    fb.emit(InstructionV2::LoadLocal(tbl));
    fb.emit(InstructionV2::LoadLocal(1));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Null,
    });
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::DictGetDefault,
        arity: 3,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(tbl));
    fb.emit(InstructionV2::LoadLocal(tbl));
    fb.emit(InstructionV2::DynUnaryAt {
        op: DynUnaryOp::TypeTag,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::ConstInt {
        ty: types.i32_ty,
        bits: 12,
    });
    fb.emit(InstructionV2::CompareAt {
        ty: types.i32_ty,
        op: CompareOpV2::Eq,
        source: sp.clone(),
    });
    let call_prim = fb.new_block();
    fb.branch(call_prim, slow);
    fb.switch_to(call_prim);
    let na2 = fb.alloc_local(d);
    fb.emit(InstructionV2::LoadLocal(0));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeList,
        arity: 1,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(na2));
    fb.emit(InstructionV2::LoadLocal(na2));
    fb.emit(InstructionV2::LoadLocal(2));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ListExtend,
        arity: 2,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::LoadLocal(tbl));
    fb.emit(InstructionV2::LoadLocal(na2));
    fb.emit(InstructionV2::LoadLocal(3));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::CallDyn,
        arity: 2,
        source: sp.clone(),
    });
    fb.ret(1);
}

// --- slow ---
fn emit_fast_call_method_slow(fb: &mut FnBuilder, sp: &SourceSpan, slow: usize) {
    // ---- slow: CallDyn(bmod.__utiny_call_method_slow, [obj,name,args,kwargs], {}) ----
    fb.switch_to(slow);
    fb.emit(InstructionV2::LoadLocal(4));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(b"__utiny_call_method_slow".to_vec()),
    });
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjGetAttr,
        arity: 2,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::LoadLocal(0));
    fb.emit(InstructionV2::LoadLocal(1));
    fb.emit(InstructionV2::LoadLocal(2));
    fb.emit(InstructionV2::LoadLocal(3));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeList,
        arity: 4,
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
}

// --- fast_cmp_ops ---
fn emit_fast_cmp_ops(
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

// --- fast_getattr ---
fn emit_fast_getattr(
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

    // 41b. __ut_fast_getattr(obj, name, bmod): instance-dict hit with no class-level
    // descriptor conflict -> probe; everything else -> full helper. IR-level MRO walk.
    {
        let mut fb = FnBuilder::new("__ut_fast_getattr", vec![d, d, d], vec![d], d);
        let slow = fb.new_block();
        // tag(obj) == 11 else slow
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
        let obj_ok = fb.new_block();
        let prim_blk = fb.new_block();
        fb.branch(obj_ok, prim_blk);
        fb.switch_to(obj_ok);
        // cid = ObjClassId(obj); cid must NOT be 1/28/29 (class/property/super objects)
        let cid = fb.alloc_local(types.i64_ty);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjClassId,
            arity: 1,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(cid));
        let cid_ok = fb.new_block();
        let chk2 = fb.new_block();
        let chk3 = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(cid));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 1,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i64_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(slow, chk2);
        fb.switch_to(chk2);
        fb.emit(InstructionV2::LoadLocal(cid));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 28,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i64_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(slow, chk3);
        fb.switch_to(chk3);
        fb.emit(InstructionV2::LoadLocal(cid));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 29,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i64_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(slow, cid_ok);
        fb.switch_to(cid_ok);
        // probe = DictGetDefault(ObjAttrsDict(obj), name, Null)
        let probe = fb.alloc_local(d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjAttrsDict,
            arity: 1,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::DictGetDefault,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(probe));
        // if probe is Null: slow (no instance attr)
        let have_probe = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(probe));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Is,
            source: sp.clone(),
        });
        fb.branch(slow, have_probe);
        fb.switch_to(have_probe);
        emit_fast_getattr_mro(&mut fb, types, d, sp, slow, have_probe, probe, cid);
        // Primitive path: tag in {5,6,7,8,9,10} -> _PRIM_METHODS method table lookup.
        fb.switch_to(prim_blk);
        let pt = fb.alloc_local(types.i32_ty);
        let tbl = fb.alloc_local(d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(pt));
        // tbl = bmod._PRIM_METHODS (dict tag->dict); entry = DictGetDefault(tbl, tag, Null)
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"_PRIM_METHODS".to_vec()),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjGetAttr,
            arity: 2,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(tbl));
        let ent = fb.alloc_local(d);
        fb.emit(InstructionV2::LoadLocal(tbl));
        fb.emit(InstructionV2::LoadLocal(pt));
        fb.emit(InstructionV2::DynBox {
            from_ty: types.i32_ty,
        });
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::DictGetDefault,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(ent));
        // if ent is Null: slow; if ent not a dict: slow
        let ent_ok = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(ent));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Is,
            source: sp.clone(),
        });
        fb.branch(slow, ent_ok);
        fb.switch_to(ent_ok);
        fb.emit(InstructionV2::LoadLocal(ent));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 9,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let have_tbl = fb.new_block();
        fb.branch(have_tbl, slow);
        fb.switch_to(have_tbl);
        // fnv = DictGetDefault(ent, name, Null); Func -> bound method
        let fnv = fb.alloc_local(d);
        fb.emit(InstructionV2::LoadLocal(ent));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::DictGetDefault,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(fnv));
        let is_fn = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(fnv));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 12,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(is_fn, slow);
        fb.switch_to(is_fn);
        let bm = fb.alloc_local(d);
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeObject {
                class_id: CID_BOUND_METHOD,
            },
            arity: 0,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(bm));
        fb.emit(InstructionV2::LoadLocal(bm));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"im_func".to_vec()),
        });
        fb.emit(InstructionV2::LoadLocal(fnv));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(bm));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"im_self".to_vec()),
        });
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjSetAttr,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(bm));
        fb.ret(1);
        emit_fast_getattr_slow(&mut fb, sp, slow);
        reg("__ut_fast_getattr", 3, fb.finish());
    }
}

// --- mro ---
#[allow(clippy::too_many_arguments)]
fn emit_fast_getattr_mro(
    fb: &mut FnBuilder,
    types: &PyIrTypes,
    d: TypeId,
    sp: &SourceSpan,
    slow: usize,
    have_probe: usize,
    probe: usize,
    cid: usize,
) {
    // MRO walk for a class-level attr named `name`: if none, return probe.
    let cls = fb.alloc_local(d);
    let mro = fb.alloc_local(d);
    let idx = fb.alloc_local(d);
    let mlen = fb.alloc_local(d);
    // cls = bmod._class_registry[cid]
    fb.emit(InstructionV2::LoadLocal(2));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(b"_class_registry".to_vec()),
    });
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjGetAttr,
        arity: 2,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::LoadLocal(cid));
    fb.emit(InstructionV2::DynBox {
        from_ty: types.i64_ty,
    });
    fb.emit(InstructionV2::DynBinaryAt {
        op: DynBinaryOp::GetItem,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(cls));
    fb.emit(InstructionV2::LoadLocal(cls));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(b"__mro__".to_vec()),
    });
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjGetAttr,
        arity: 2,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(mro));
    fb.emit(InstructionV2::LoadLocal(mro));
    fb.emit(InstructionV2::DynUnaryAt {
        op: DynUnaryOp::Len,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::DynBox {
        from_ty: types.i64_ty,
    });
    fb.emit(InstructionV2::StoreLocal(mlen));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::BigInt("0".to_owned()),
    });
    fb.emit(InstructionV2::StoreLocal(idx));
    let loop_blk = fb.new_block();
    let body_blk = fb.new_block();
    fb.jump(loop_blk);
    fb.switch_to(loop_blk);
    fb.emit(InstructionV2::LoadLocal(idx));
    fb.emit(InstructionV2::LoadLocal(mlen));
    fb.emit(InstructionV2::DynBinaryAt {
        op: DynBinaryOp::Lt,
        source: sp.clone(),
    });
    fb.branch(body_blk, have_probe);
    // wait: reuse have_probe? no — use a dedicated "found probe" target = slow
    fb.switch_to(body_blk);
    let next_blk = fb.new_block();
    fb.emit(InstructionV2::LoadLocal(mro));
    fb.emit(InstructionV2::LoadLocal(idx));
    fb.emit(InstructionV2::DynBinaryAt {
        op: DynBinaryOp::GetItem,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::LoadLocal(1));
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::ObjHasAttr,
        arity: 2,
        source: sp.clone(),
    });
    fb.branch(slow, next_blk);
    fb.switch_to(next_blk);
    fb.emit(InstructionV2::LoadLocal(idx));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::BigInt("1".to_owned()),
    });
    fb.emit(InstructionV2::DynBinaryAt {
        op: DynBinaryOp::Add,
        source: sp.clone(),
    });
    fb.emit(InstructionV2::StoreLocal(idx));
    fb.jump(loop_blk);
    // Return probe when MRO has no class-level attr.
    fb.switch_to(have_probe);
    fb.emit(InstructionV2::LoadLocal(probe));
    fb.ret(1);
}

// --- slow ---
fn emit_fast_getattr_slow(fb: &mut FnBuilder, sp: &SourceSpan, slow: usize) {
    // Slow: CallDyn(bmod.__utiny_getattr, [obj, name], {})
    fb.switch_to(slow);
    fb.emit(InstructionV2::LoadLocal(2));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(b"__utiny_getattr".to_vec()),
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
}

// --- fast_getitem ---
fn emit_fast_getitem(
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

    // __ut_fast_getitem(obj, key, bmod): dict probe / sequence int index with inline
    // bounds and negative-index resolution; everything else falls back to the helper.
    {
        let mut fb = FnBuilder::new("__ut_fast_getitem", vec![d, d, d], vec![d], d);
        let slow = fb.new_block();
        // Dict fast path FIRST (hottest): tag(obj) == 9 and hashable key (tag < 8:
        // Null/Bool/Int/Float/Complex/Str/Bytes/Tuple) -> probe + raw GetItem.
        // Plain dicts have no `__missing__`, so a miss safely delegates to slow.
        let not_dict0 = fb.new_block();
        let dict0 = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 9,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(dict0, not_dict0);
        fb.switch_to(dict0);
        let probe = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(1));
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
            op: CompareOpV2::Lt,
            source: sp.clone(),
        });
        fb.branch(probe, slow);
        fb.switch_to(probe);
        let dict_hit0 = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Contains,
            source: sp.clone(),
        });
        fb.branch(dict_hit0, slow);
        fb.switch_to(dict_hit0);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: sp.clone(),
        });
        fb.ret(1);
        fb.switch_to(not_dict0);
        // Slice key fast path: cid(key) == 33 (native slice) -> raw slice get.
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjClassId,
            arity: 1,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 33,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i64_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let not_slice = fb.new_block();
        let is_slice = fb.new_block();
        fb.branch(is_slice, not_slice);
        fb.switch_to(is_slice);
        for (i, attr) in ["start", "stop", "step"].iter().enumerate() {
            let _ = i;
            fb.emit(InstructionV2::LoadLocal(1));
            fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Str(attr.as_bytes().to_vec()),
            });
            fb.emit(InstructionV2::DynContainerAt {
                op: DynContainerOp::ObjGetAttr,
                arity: 2,
                source: sp.clone(),
            });
        }
        // stack: [start, stop, step]; need [obj, start, stop, step]
        let st = fb.alloc_local(d);
        let sp2 = fb.alloc_local(d);
        let stp = fb.alloc_local(d);
        fb.emit(InstructionV2::StoreLocal(stp));
        fb.emit(InstructionV2::StoreLocal(sp2));
        fb.emit(InstructionV2::StoreLocal(st));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(st));
        fb.emit(InstructionV2::LoadLocal(sp2));
        fb.emit(InstructionV2::LoadLocal(stp));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::SliceGet,
            arity: 4,
            source: sp.clone(),
        });
        fb.ret(1);
        fb.switch_to(not_slice);
        // key tag must be 1 or 2 (bool/int)
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        let ktag = fb.alloc_local(types.i32_ty);
        fb.emit(InstructionV2::StoreLocal(ktag));
        let key_ok = fb.new_block();
        let key_bool = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(ktag));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 2,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(key_ok, key_bool);
        fb.switch_to(key_bool);
        fb.emit(InstructionV2::LoadLocal(ktag));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 1,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(key_ok, slow);
        fb.switch_to(key_ok);
        // obj tag dispatch
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        let otag = fb.alloc_local(types.i32_ty);
        fb.emit(InstructionV2::StoreLocal(otag));
        let dict_blk = fb.new_block();
        let not_dict = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(otag));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 9,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(dict_blk, not_dict);
        // dict: key in obj ? raw getitem : slow
        fb.switch_to(dict_blk);
        let dict_hit = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Contains,
            source: sp.clone(),
        });
        fb.branch(dict_hit, slow);
        fb.switch_to(dict_hit);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: sp.clone(),
        });
        fb.ret(1);
        // sequence: otag in {5,6,7,8}
        fb.switch_to(not_dict);
        let seq_ok = fb.new_block();
        let mut nxt = not_dict;
        for tag in [5_i64, 6, 7, 8] {
            let eq_blk = fb.new_block();
            fb.switch_to(nxt);
            nxt = fb.new_block();
            fb.emit(InstructionV2::LoadLocal(otag));
            fb.emit(InstructionV2::ConstInt {
                ty: types.i32_ty,
                bits: tag as u64,
            });
            fb.emit(InstructionV2::CompareAt {
                ty: types.i32_ty,
                op: CompareOpV2::Eq,
                source: sp.clone(),
            });
            fb.branch(eq_blk, nxt);
            fb.switch_to(eq_blk);
            fb.jump(seq_ok);
        }
        fb.switch_to(nxt);
        fb.jump(slow);
        // bounds resolution
        fb.switch_to(seq_ok);
        let j = fb.alloc_local(d);
        let len_t = fb.alloc_local(d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Len,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.i64_ty,
        });
        fb.emit(InstructionV2::StoreLocal(len_t));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::StoreLocal(j));
        let neg_blk = fb.new_block();
        let nonneg = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt("0".to_owned()),
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Lt,
            source: sp.clone(),
        });
        fb.branch(neg_blk, nonneg);
        fb.switch_to(neg_blk);
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::LoadLocal(len_t));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Add,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(j));
        fb.jump(nonneg);
        fb.switch_to(nonneg);
        let lo_ok = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt("0".to_owned()),
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Lt,
            source: sp.clone(),
        });
        fb.branch(slow, lo_ok);
        fb.switch_to(lo_ok);
        let get_blk = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::LoadLocal(len_t));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Ge,
            source: sp.clone(),
        });
        fb.branch(slow, get_blk);
        fb.switch_to(get_blk);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: sp.clone(),
        });
        fb.ret(1);
        emit_fast_getitem_slow(&mut fb, sp, slow);
        reg("__ut_fast_getitem", 3, fb.finish());
    }
}

// --- slow ---
fn emit_fast_getitem_slow(fb: &mut FnBuilder, sp: &SourceSpan, slow: usize) {
    // slow: CallDyn(bmod.__utiny_getitem, [obj, key], {})
    fb.switch_to(slow);
    fb.emit(InstructionV2::LoadLocal(2));
    fb.emit(InstructionV2::DynConst {
        lit: DynLiteral::Str(b"__utiny_getitem".to_vec()),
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
}

// --- fast_iadd ---
fn emit_fast_iadd(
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

// --- fast_setattr ---
fn emit_fast_setattr(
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

    // 42. __ut_fast_setattr(obj, name, val, bmod): property-fset check then raw set.
    {
        let mut fb = FnBuilder::new("__ut_fast_setattr", vec![d, d, d, d], vec![d], d);
        let slow = fb.new_block();
        let set_raw = fb.new_block();
        // tag(obj) == 11 else slow (primitive attr set is an error via helper)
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
        fb.branch(set_raw, slow);
        // Slow path: CallDyn(bmod.__utiny_setattr, [obj, name, val], {})
        fb.switch_to(slow);
        fb.emit(InstructionV2::LoadLocal(3));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__utiny_setattr".to_vec()),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjGetAttr,
            arity: 2,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 3,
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
        // Raw path: defer entirely to the helper when the class defines a data
        // descriptor named `name` (property): reuse __ut_fast_getattr's MRO walk? To
        // keep this cheap, do a direct MRO scan with ObjHasAttr and fall to slow when
        // any class-level attr exists.
        fb.switch_to(set_raw);
        let cid = fb.alloc_local(types.i64_ty);
        let cls = fb.alloc_local(d);
        let mro = fb.alloc_local(d);
        let idx = fb.alloc_local(d);
        let mlen = fb.alloc_local(d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjClassId,
            arity: 1,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(cid));
        fb.emit(InstructionV2::LoadLocal(3));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"_class_registry".to_vec()),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjGetAttr,
            arity: 2,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(cid));
        fb.emit(InstructionV2::DynBox {
            from_ty: types.i64_ty,
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(cls));
        fb.emit(InstructionV2::LoadLocal(cls));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__mro__".to_vec()),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjGetAttr,
            arity: 2,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(mro));
        fb.emit(InstructionV2::LoadLocal(mro));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Len,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.i64_ty,
        });
        fb.emit(InstructionV2::StoreLocal(mlen));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt("0".to_owned()),
        });
        fb.emit(InstructionV2::StoreLocal(idx));
        let loop_blk = fb.new_block();
        let body_blk = fb.new_block();
        let done_blk = fb.new_block();
        fb.jump(loop_blk);
        fb.switch_to(loop_blk);
        fb.emit(InstructionV2::LoadLocal(idx));
        fb.emit(InstructionV2::LoadLocal(mlen));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Lt,
            source: sp.clone(),
        });
        fb.branch(body_blk, done_blk);
        fb.switch_to(body_blk);
        let next_blk = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(mro));
        fb.emit(InstructionV2::LoadLocal(idx));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjHasAttr,
            arity: 2,
            source: sp.clone(),
        });
        // If any class-level attr named `name` exists, it may be a descriptor: slow.
        let is_prop = fb.new_block();
        fb.branch(is_prop, next_blk);
        fb.switch_to(is_prop);
        // Check the class attr is a property (cid 28) before choosing slow.
        fb.emit(InstructionV2::LoadLocal(mro));
        fb.emit(InstructionV2::LoadLocal(idx));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjGetAttr,
            arity: 2,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjClassId,
            arity: 1,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 28,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i64_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(slow, done_blk);
        fb.switch_to(next_blk);
        fb.emit(InstructionV2::LoadLocal(idx));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt("1".to_owned()),
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Add,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(idx));
        fb.jump(loop_blk);
        // No property found: raw instance-dict set.
        fb.switch_to(done_blk);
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
        reg("__ut_fast_setattr", 4, fb.finish());
    }
}

// --- fast_setitem ---
fn emit_fast_setitem(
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

    // 44. __ut_fast_setitem(a, i, v, bmod): list int index / dict set fast path.
    {
        let mut fb = FnBuilder::new("__ut_fast_setitem", vec![d, d, d, d], vec![d], d);
        let slow = fb.new_block();
        let not_dict = fb.new_block();
        // dict fast path: tag(a) == 9 -> raw SetItem
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        let otag = fb.alloc_local(types.i32_ty);
        fb.emit(InstructionV2::StoreLocal(otag));
        fb.emit(InstructionV2::LoadLocal(otag));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 9,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let dict_blk = fb.new_block();
        fb.branch(dict_blk, not_dict);
        fb.switch_to(dict_blk);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::SetItem,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.ret(1);
        // list fast path: tag(a) == 8 and int key with bounds
        fb.switch_to(not_dict);
        let key_ok = fb.new_block();
        let key_bool = fb.new_block();
        let ktag = fb.alloc_local(types.i32_ty);
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::TypeTag,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(ktag));
        fb.emit(InstructionV2::LoadLocal(ktag));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 2,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(key_ok, key_bool);
        fb.switch_to(key_bool);
        fb.emit(InstructionV2::LoadLocal(ktag));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 1,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        fb.branch(key_ok, slow);
        fb.switch_to(key_ok);
        fb.emit(InstructionV2::LoadLocal(otag));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i32_ty,
            bits: 8,
        });
        fb.emit(InstructionV2::CompareAt {
            ty: types.i32_ty,
            op: CompareOpV2::Eq,
            source: sp.clone(),
        });
        let list_blk = fb.new_block();
        fb.branch(list_blk, slow);
        fb.switch_to(list_blk);
        // bounds: j = key; if j < 0: j += len; if j < 0 or j >= len: slow
        let j = fb.alloc_local(d);
        let len_t = fb.alloc_local(d);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Len,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.i64_ty,
        });
        fb.emit(InstructionV2::StoreLocal(len_t));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::StoreLocal(j));
        let neg_blk = fb.new_block();
        let nonneg = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt("0".to_owned()),
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Lt,
            source: sp.clone(),
        });
        fb.branch(neg_blk, nonneg);
        fb.switch_to(neg_blk);
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::LoadLocal(len_t));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Add,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(j));
        fb.jump(nonneg);
        fb.switch_to(nonneg);
        let lo_ok = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt("0".to_owned()),
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Lt,
            source: sp.clone(),
        });
        fb.branch(slow, lo_ok);
        fb.switch_to(lo_ok);
        let set_blk = fb.new_block();
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::LoadLocal(len_t));
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Ge,
            source: sp.clone(),
        });
        fb.branch(slow, set_blk);
        fb.switch_to(set_blk);
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(j));
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::SetItem,
            arity: 3,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        fb.ret(1);
        // slow: CallDyn(bmod.__utiny_setitem, [a, i, v], {})
        fb.switch_to(slow);
        fb.emit(InstructionV2::LoadLocal(3));
        fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(b"__utiny_setitem".to_vec()),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ObjGetAttr,
            arity: 2,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(1));
        fb.emit(InstructionV2::LoadLocal(2));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 3,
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
        reg("__ut_fast_setitem", 4, fb.finish());
    }
}

// --- math_ops ---
fn emit_math_ops(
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

// --- object_model_ops ---
fn emit_object_model_ops(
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

// --- object_ops ---
fn emit_object_ops(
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

// --- raw_ops ---
fn emit_raw_ops(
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

// --- sequence_ops ---
fn emit_sequence_ops(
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

    // 28. __ut_list_to_tuple(lst) -> tuple (builds a DynVal::Tuple from a DynVal::List)
    {
        let mut fb = FnBuilder::new("__ut_list_to_tuple", vec![d], vec![d], d);
        let out_slot = fb.alloc_local(d);
        let len_slot = fb.alloc_local(types.i64_ty);
        let idx_slot = fb.alloc_local(types.i64_ty);
        let head = fb.new_block();
        let body = fb.new_block();
        let done = fb.new_block();

        // out = ()
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeTuple,
            arity: 0,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(out_slot));
        // len = len(lst)
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnaryAt {
            op: DynUnaryOp::Len,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(len_slot));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 0,
        });
        fb.emit(InstructionV2::StoreLocal(idx_slot));
        fb.jump(head);

        fb.switch_to(head);
        fb.emit(InstructionV2::LoadLocal(idx_slot));
        fb.emit(InstructionV2::LoadLocal(len_slot));
        fb.emit(InstructionV2::CompareAt {
            ty: types.i64_ty,
            op: CompareOpV2::Lt,
            source: sp.clone(),
        });
        fb.branch(body, done);

        fb.switch_to(body);
        fb.emit(InstructionV2::LoadLocal(out_slot));
        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::LoadLocal(idx_slot));
        fb.emit(InstructionV2::DynBox {
            from_ty: types.i64_ty,
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::GetItem,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeTuple,
            arity: 1,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::DynBinaryAt {
            op: DynBinaryOp::Add,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(out_slot));
        fb.emit(InstructionV2::LoadLocal(idx_slot));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 1,
        });
        fb.emit(InstructionV2::IntOpAt {
            ty: types.i64_ty,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(idx_slot));
        fb.jump(head);

        fb.switch_to(done);
        fb.emit(InstructionV2::LoadLocal(out_slot));
        fb.ret(1);
        reg("__ut_list_to_tuple", 1, fb.finish());
    }
}

// --- text_ops ---
fn emit_text_ops(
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

    // 30. __ut_str_to_byte_list(s) -> list[int] (UTF-8 bytes of str)
    {
        let mut fb = FnBuilder::new("__ut_str_to_byte_list", vec![d], vec![d], d);
        let str_slot = fb.alloc_local(types.string_ty);
        let len_slot = fb.alloc_local(types.i64_ty);
        let idx_slot = fb.alloc_local(types.i64_ty);
        let out_slot = fb.alloc_local(d);
        let head = fb.new_block();
        let body = fb.new_block();
        let done = fb.new_block();

        fb.emit(InstructionV2::LoadLocal(0));
        fb.emit(InstructionV2::DynUnboxAt {
            to_ty: types.string_ty,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(str_slot));
        fb.emit(InstructionV2::LoadLocal(str_slot));
        fb.emit(InstructionV2::StringLen);
        fb.emit(InstructionV2::StoreLocal(len_slot));
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 0,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(out_slot));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 0,
        });
        fb.emit(InstructionV2::StoreLocal(idx_slot));
        fb.jump(head);

        fb.switch_to(head);
        fb.emit(InstructionV2::LoadLocal(idx_slot));
        fb.emit(InstructionV2::LoadLocal(len_slot));
        fb.emit(InstructionV2::CompareAt {
            ty: types.i64_ty,
            op: CompareOpV2::Lt,
            source: sp.clone(),
        });
        fb.branch(body, done);

        fb.switch_to(body);
        fb.emit(InstructionV2::LoadLocal(out_slot));
        fb.emit(InstructionV2::LoadLocal(str_slot));
        fb.emit(InstructionV2::LoadLocal(idx_slot));
        fb.emit(InstructionV2::StringIndexAt { source: sp.clone() });
        fb.emit(InstructionV2::DynBox {
            from_ty: types.u8_ty,
        });
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::ListPush,
            arity: 2,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::LoadLocal(idx_slot));
        fb.emit(InstructionV2::ConstInt {
            ty: types.i64_ty,
            bits: 1,
        });
        fb.emit(InstructionV2::IntOpAt {
            ty: types.i64_ty,
            op: IntOp::Add,
            overflow: OverflowMode::Wrapping,
            source: sp.clone(),
        });
        fb.emit(InstructionV2::StoreLocal(idx_slot));
        fb.jump(head);

        fb.switch_to(done);
        fb.emit(InstructionV2::LoadLocal(out_slot));
        fb.ret(1);
        reg("__ut_str_to_byte_list", 1, fb.finish());
    }

    // 31. __ut_byte_table() -> list of 256 single-byte `bytes` objects for O(1) runtime bytes construction
    {
        let mut fb = FnBuilder::new("__ut_byte_table", vec![], vec![d], d);
        for b in 0..=255_u8 {
            fb.emit(InstructionV2::DynConst {
                lit: DynLiteral::Bytes(vec![b]),
            });
        }
        fb.emit(InstructionV2::DynContainerAt {
            op: DynContainerOp::MakeList,
            arity: 256,
            source: sp.clone(),
        });
        fb.ret(1);
        reg("__ut_byte_table", 0, fb.finish());
    }
}

// --- emit_class_allocator_fn ---
/// Emits a 0-overhead allocator function `(args: DynValue, kwargs: DynValue) -> Object(cid)`
/// for a given class ID so `CallDyn(cls.__alloc__, [], {})` creates an instance of `cid`.
pub fn emit_class_allocator(
    types: &PyIrTypes,
    functions: &mut Vec<FunctionIrV2>,
    cid: u32,
) -> usize {
    let d = types.dyn_ty;
    let mut fb = FnBuilder::new(format!("__ut_alloc_c{cid}"), vec![d, d], vec![d], d);
    fb.emit(InstructionV2::DynContainerAt {
        op: DynContainerOp::MakeObject { class_id: cid },
        arity: 0,
        source: rt_span(),
    });
    fb.ret(1);
    let idx = functions.len();
    functions.push(fb.finish());
    idx
}

// --- py_ir_types ---
impl PyIrTypes {
    pub fn new(table: &mut TypeTable) -> Self {
        let unit = table.unit_id();
        let bool_ty = table.bool_id();
        let u8_ty = table.u8_id();
        let i32_ty = table.i32_id();
        let u32_ty = table.u32_id();
        let i64_ty = table.i64_id();
        let f64_ty = table.f64_id();
        let complex128_ty = table.complex128_id();
        let string_ty = table.string_id();
        let dyn_ty = table.intern(TypeKind::DynValue);
        let ptr_dyn_ty = table.intern(TypeKind::Pointer {
            target: dyn_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        let u8_slice_ty = table.intern(TypeKind::Slice { elem: u8_ty });
        let fn_plain_ty = table.intern(TypeKind::Func {
            params: vec![dyn_ty, dyn_ty],
            results: vec![dyn_ty],
            is_closure: false,
        });
        let fn_closure_ty = table.intern(TypeKind::Func {
            params: vec![dyn_ty, dyn_ty],
            results: vec![dyn_ty],
            is_closure: true,
        });
        let fn_gen_step_ty = fn_plain_ty;
        let exc_packet_ty = table.intern(TypeKind::Struct {
            nominal_id: NominalId {
                profile: "py3/0.1".to_owned(),
                file: "<runtime>".to_owned(),
                name: "py_exc_packet".to_owned(),
                def_digest: "py3.exc_packet.v1".to_owned(),
            },
            fields: vec![
                StructFieldDef {
                    name: "exc".to_owned(),
                    ty: dyn_ty,
                    byte_offset: 0,
                    bitfield: None,
                    embedded: false,
                },
                StructFieldDef {
                    name: "display".to_owned(),
                    ty: string_ty,
                    byte_offset: 8,
                    bitfield: None,
                    embedded: false,
                },
            ],
            size: 24,
            align: 8,
            has_flex_array: false,
        });
        Self {
            unit,
            bool_ty,
            u8_ty,
            i32_ty,
            u32_ty,
            i64_ty,
            f64_ty,
            complex128_ty,
            string_ty,
            dyn_ty,
            ptr_dyn_ty,
            u8_slice_ty,
            fn_plain_ty,
            fn_closure_ty,
            fn_gen_step_ty,
            exc_packet_ty,
        }
    }
}

pub fn rt_span() -> SourceSpan {
    SourceSpan {
        file: "py3_runtime.py".to_owned(),
        start: 0,
        end: 0,
    }
}

/// Safe basic-block builder for `FunctionIrV2` that pre-initializes all local slots in block 0
/// so `verify_ir_v2` never reports `E-IR-UNINITIALIZED`.
pub struct FnBuilder {
    pub name: String,
    pub params: Vec<TypeId>,
    pub results: Vec<TypeId>,
    pub local_tys: Vec<TypeId>, // includes params at 0..params.len()
    pub free_dyn_temps: Vec<usize>,
    pub blocks: Vec<BlockIrV2>,
    pub cur_block: usize,
    pub terminated: bool,
    pub dyn_ty: TypeId,
}

impl FnBuilder {
    pub fn new(
        name: impl Into<String>,
        params: Vec<TypeId>,
        results: Vec<TypeId>,
        dyn_ty: TypeId,
    ) -> Self {
        let local_tys = params.clone();
        // Block 0 is the prologue block where all local declarations & zero-initializations go,
        // jumping immediately to Block 1 (body entry).
        let entry_prologue = BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Jump { target: 1 },
        };
        let body_start = BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        };
        Self {
            name: name.into(),
            params,
            results,
            local_tys,
            free_dyn_temps: Vec::new(),
            blocks: vec![entry_prologue, body_start],
            cur_block: 1,
            terminated: false,
            dyn_ty,
        }
    }

    pub fn alloc_local(&mut self, ty: TypeId) -> usize {
        let slot = self.local_tys.len();
        self.local_tys.push(ty);
        slot
    }

    pub fn alloc_dyn_temp(&mut self) -> usize {
        if let Some(slot) = self.free_dyn_temps.pop() {
            slot
        } else {
            self.alloc_local(self.dyn_ty)
        }
    }

    pub fn free_dyn_temp(&mut self, slot: usize) {
        self.free_dyn_temps.push(slot);
    }

    pub fn new_block(&mut self) -> usize {
        let idx = self.blocks.len();
        self.blocks.push(BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        });
        idx
    }

    pub fn switch_to(&mut self, block: usize) {
        self.cur_block = block;
        self.terminated = false;
    }

    pub fn emit(&mut self, inst: InstructionV2) {
        if !self.terminated {
            self.blocks[self.cur_block].instructions.push(inst);
        }
    }

    pub fn terminate(&mut self, term: TerminatorV2) {
        if !self.terminated {
            self.blocks[self.cur_block].terminator = term;
            self.terminated = true;
        }
    }

    pub fn jump(&mut self, target: usize) {
        self.terminate(TerminatorV2::Jump { target });
    }

    pub fn branch(&mut self, if_true: usize, if_false: usize) {
        self.terminate(TerminatorV2::Branch { if_true, if_false });
    }

    pub fn ret(&mut self, count: usize) {
        self.terminate(TerminatorV2::Return { count });
    }

    pub fn finish(mut self) -> FunctionIrV2 {
        // Populate block 0 with Local(slot, ty) + ZeroInit/DynConst(Null) + StoreLocal(slot)
        // for every non-parameter local slot.
        let mut init_insts = Vec::with_capacity((self.local_tys.len() - self.params.len()) * 3);
        for slot in self.params.len()..self.local_tys.len() {
            let ty = self.local_tys[slot];
            init_insts.push(InstructionV2::Local(slot, ty));
            if ty == self.dyn_ty {
                init_insts.push(InstructionV2::DynConst {
                    lit: DynLiteral::Null,
                });
            } else {
                init_insts.push(InstructionV2::ZeroInit(ty));
            }
            init_insts.push(InstructionV2::StoreLocal(slot));
        }
        self.blocks[0].instructions = init_insts;
        self.blocks[0].terminator = TerminatorV2::Jump { target: 1 };

        FunctionIrV2 {
            name: self.name,
            params: self.params,
            results: self.results,
            entry: 0,
            blocks: self.blocks,
        }
    }
}

/// Registry of emitted low-level atomic IR intrinsic function indices (`__ut_*`).
#[derive(Debug, Default)]
pub struct IntrinsicTable {
    /// Maps intrinsic name -> `(fn_idx, param_count)` where all params & result are `DynValue`.
    pub funcs: BTreeMap<String, (usize, usize)>,
    /// Per-class object allocator `(args, kwargs) -> Object(cid)` function index.
    pub class_allocs: BTreeMap<u32, usize>,
}

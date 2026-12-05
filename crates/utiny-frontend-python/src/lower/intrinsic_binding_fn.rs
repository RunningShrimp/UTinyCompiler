use super::*;

/// Maps Python-level `__utiny_*` compiler intrinsic names (used by the virtual stdlib and the
/// `__py_rt` layer) to the low-level `__ut_*` IR intrinsic function names registered by
/// [`emit_all_intrinsics`]. Names absent from this table resolve as ordinary globals.
pub(super) fn intrinsic_binding(name: &str) -> Option<&'static str> {
    Some(match name {
        "__utiny_write_stdout" => "__ut_stdout",
        "__utiny_write_stderr" => "__ut_stderr",
        "__utiny_type_tag" => "__ut_type_tag",
        "__utiny_raw_len" => "__ut_dyn_len",
        "__utiny_raw_tostr" => "__ut_dyn_str",
        "__utiny_raw_repr" => "__ut_dyn_repr",
        "__utiny_raw_truthy" => "__ut_dyn_truthy",
        "__utiny_obj_class_id" => "__ut_obj_cid",
        "__utiny_obj_attrs" => "__ut_obj_attrs",
        "__utiny_obj_hasattr" => "__ut_obj_hasattr",
        "__utiny_obj_getattr" => "__ut_obj_getattr",
        "__utiny_obj_setattr" => "__ut_obj_setattr",
        "__utiny_obj_set_raw" => "__ut_obj_setattr",
        "__utiny_obj_delattr" => "__ut_obj_delattr",
        "__utiny_call_dyn" => "__ut_call_dyn",
        "__utiny_raw_getitem" => "__ut_raw_getitem",
        "__utiny_raw_contains" => "__ut_raw_contains",
        "__utiny_raw_eq" => "__ut_raw_eq",
        "__utiny_raw_ne" => "__ut_raw_ne",
        "__utiny_raw_lt" => "__ut_raw_lt",
        "__utiny_raw_le" => "__ut_raw_le",
        "__utiny_raw_gt" => "__ut_raw_gt",
        "__utiny_raw_ge" => "__ut_raw_ge",
        "__utiny_raw_is" => "__ut_raw_is",
        "__utiny_raw_add" => "__ut_raw_add",
        "__utiny_raw_sub" => "__ut_raw_sub",
        "__utiny_raw_mul" => "__ut_raw_mul",
        "__utiny_raw_truediv" => "__ut_raw_truediv",
        "__utiny_raw_floordiv" => "__ut_raw_floordiv",
        "__utiny_raw_mod" => "__ut_raw_mod",
        "__utiny_raw_pow" => "__ut_raw_pow",
        "__utiny_raw_bitand" => "__ut_raw_bitand",
        "__utiny_raw_bitor" => "__ut_raw_bitor",
        "__utiny_raw_bitxor" => "__ut_raw_bitxor",
        "__utiny_raw_shl" => "__ut_raw_shl",
        "__utiny_raw_shr" => "__ut_raw_shr",
        "__utiny_raw_neg" => "__ut_raw_neg",
        "__utiny_raw_pos" => "__ut_raw_pos",
        "__utiny_raw_bitnot" => "__ut_raw_bitnot",
        "__utiny_list_push" => "__ut_list_push",
        "__utiny_list_pop" => "__ut_list_pop",
        "__utiny_list_extend" => "__ut_list_extend",
        "__utiny_list_insert" => "__ut_list_insert",
        "__utiny_list_remove" => "__ut_list_remove",
        "__utiny_list_reverse" => "__ut_list_reverse",
        "__utiny_list_to_tuple" => "__ut_list_to_tuple",
        "__utiny_dict_keys" => "__ut_dict_keys",
        "__utiny_dict_values" => "__ut_dict_values",
        "__utiny_dict_items" => "__ut_dict_items",
        "__utiny_dict_get" => "__ut_dict_get",
        "__utiny_dict_pop" => "__ut_dict_pop",
        "__utiny_dict_update" => "__ut_dict_update",
        "__utiny_set_add" => "__ut_set_add",
        "__utiny_set_discard" => "__ut_set_discard",
        "__utiny_set_union" => "__ut_set_union",
        "__utiny_set_inter" => "__ut_set_inter",
        "__utiny_set_diff" => "__ut_set_diff",
        "__utiny_raw_slice_get" => "__ut_slice_get",
        "__utiny_raw_slice_set" => "__ut_slice_set",
        "__utiny_raw_setitem" => "__ut_set_item",
        "__utiny_raw_delitem" => "__ut_del_item",
        "__utiny_make_empty_set" => "__ut_make_empty_set",
        "__utiny_make_plain_object" => "__ut_make_plain_object",
        "__utiny_make_property" => "__ut_make_property",
        "__utiny_make_staticmethod" => "__ut_make_staticmethod",
        "__utiny_make_classmethod" => "__ut_make_classmethod",
        "__utiny_make_super" => "__ut_make_super",
        "__utiny_make_bound_method" => "__ut_make_bound_method",
        "__utiny_make_seq_iter" => "__ut_make_seq_iter",
        "__utiny_make_generator" => "__ut_make_generator",
        "__utiny_make_slice" => "__ut_make_slice",
        "__utiny_make_class_obj" => "__ut_make_class_obj",
        "__utiny_new_ellipsis" => "__ut_new_ellipsis",
        "__utiny_new_not_impl" => "__ut_new_not_impl",
        "__utiny_sentinel" => "__ut_make_plain_object",
        "__utiny_math_sqrt" => "__ut_math_sqrt",
        "__utiny_math_floor" => "__ut_math_floor",
        "__utiny_math_ceil" => "__ut_math_ceil",
        "__utiny_math_trunc" => "__ut_math_trunc",
        "__utiny_math_round" => "__ut_math_round",
        "__utiny_math_fabs" => "__ut_math_fabs",
        "__utiny_math_sin" => "__ut_math_sin",
        "__utiny_math_cos" => "__ut_math_cos",
        "__utiny_math_tan" => "__ut_math_tan",
        "__utiny_math_log" => "__ut_math_log",
        "__utiny_math_exp" => "__ut_math_exp",
        "__utiny_math_pow" => "__ut_math_pow",
        "__utiny_math_fmod" => "__ut_math_fmod",
        "__utiny_math_atan2" => "__ut_math_atan2",
        "__utiny_format_f64_prec" => "__ut_format_f64_prec",
        "__utiny_ord" => "__ut_ord",
        "__utiny_chr" => "__ut_chr",
        "__utiny_parse_f64" => "__ut_parse_f64",
        "__utiny_int_to_float" => "__ut_float_from_num",
        "__utiny_float_to_int" => "__ut_int_from_float",
        "__utiny_complex_make" => "__ut_complex_make",
        "__utiny_complex_real" => "__ut_complex_real",
        "__utiny_complex_imag" => "__ut_complex_imag",
        "__utiny_bytes_to_str" => "__ut_bytes_to_str",
        "__utiny_str_to_byte_list" => "__ut_str_to_byte_list",
        "__utiny_byte_table" => "__ut_byte_table",
        "__utiny_raise_packet" => "__ut_raise_packet",
        _ => return None,
    })
}

pub(super) fn binop_helper(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "__utiny_add",
        BinOp::Sub => "__utiny_sub",
        BinOp::Mult => "__utiny_mul",
        BinOp::MatMult => "__utiny_matmul",
        BinOp::Div => "__utiny_truediv",
        BinOp::FloorDiv => "__utiny_floordiv",
        BinOp::Mod => "__utiny_mod",
        BinOp::Pow => "__utiny_pow",
        BinOp::LShift => "__utiny_shl",
        BinOp::RShift => "__utiny_shr",
        BinOp::BitOr => "__utiny_bitor",
        BinOp::BitXor => "__utiny_bitxor",
        BinOp::BitAnd => "__utiny_bitand",
    }
}

pub(super) fn aug_helper(op: BinOp) -> &'static str {
    if op == BinOp::Add {
        "__utiny_iadd"
    } else {
        binop_helper(op)
    }
}

pub(super) fn fast_cmp_helper(op: CmpOp) -> &'static str {
    match op {
        CmpOp::Eq => "__ut_fast_eq",
        CmpOp::NotEq => "__ut_fast_ne",
        CmpOp::Lt => "__ut_fast_lt",
        CmpOp::LtE => "__ut_fast_le",
        CmpOp::Gt => "__ut_fast_gt",
        CmpOp::GtE => "__ut_fast_ge",
        _ => "__ut_fast_eq",
    }
}

// ============================================================================
// Function site emission
// ============================================================================

// The context bundles every per-site emission input; a params struct would
// only rename the same nine values.
#[allow(clippy::too_many_arguments)]
pub(super) fn make_ctx<'a>(
    prog: &'a ProgView,
    name: impl Into<String>,
    module_file: &str,
    module_idx: usize,
    site_key: i64,
    env_ptr_ty: TypeId,
    cell_index: BTreeMap<String, usize>,
    globals: BTreeSet<String>,
    env_n_cells: usize,
) -> FnCtx<'a> {
    let fb = FnBuilder::new(
        name,
        vec![env_ptr_ty, prog.types.dyn_ty, prog.types.dyn_ty],
        vec![prog.types.dyn_ty],
        prog.types.dyn_ty,
    );
    FnCtx {
        prog,
        fb,
        types: prog.types,
        ptr_ptr_dyn: prog.ptr_ptr_dyn,
        packet_ty: prog.packet_ty,
        env_local: 0,
        env_ptr_ty,
        env_n_cells,
        cell_index,
        globals,
        class_mode: None,
        enclosing_class: None,
        self_name: None,
        module_idx,
        site_key,
        loop_stack: Vec::new(),
        finally_stack: Vec::new(),
        gstate: None,
        cur_file: module_file.to_owned(),
        cur_span: 0..0,
    }
}

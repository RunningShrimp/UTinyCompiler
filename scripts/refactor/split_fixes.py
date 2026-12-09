"""What the compiler asked for: the table phase B reads besides its rules.

Every entry answers one diagnostic of
``cargo clippy -p <package> --all-targets --message-format=json -- -D warnings``
run on a rendered tree, and changes nothing but a visibility or an import:

``fields``    E0616 / E0451: a piece reads a private field of a struct that moved
              into another piece; the field becomes ``pub(super)`` (``pub(crate)``
              where the struct sits at a crate root).
``methods``   E0624: a piece calls a private inherent method that moved into
              another piece; likewise.
``uses``      E0412 / E0425 / E0432 / E0433: a name the rules did not re-export
              because nothing in reference position names it (it sits inside a
              ``format!`` argument, say).
``no_uses``   unused_imports in a parent file: an item is re-exported, nothing needs it.
``globs``     a piece needs ``use super::*;`` for a name the rules did not find.
``no_globs``  unused_imports in a piece: ``use super::*;`` is not needed.

The key is the file the item is defined in, as it is before the step; a pair is
written ``Type="member member"`` (``spec.members``). Rendering refuses a pair that
does not name a private member, so the table cannot go stale silently. The
entries were collected crate by crate, in step order; a new one is added under
the file that defines the item, never by editing a generated piece.
"""

from __future__ import annotations

import split_spec as spec

FIXES: dict[str, spec.Fix] = {
    # `GO_STD_*` are `const`s: a piece is not named after a constant, the
    # table calls each piece after what it holds (the go package source).
    "crates/utiny-stdlib/src/go1_stdlib.rs": spec.Fix(
        names={
            "go_std_strings": "strings_source",
            "go_std_sort": "sort_source",
            "go_std_math_bits": "math_bits_source",
            "go_std_utf8": "utf8_source",
        }
    ),
    # `VIRTUAL_PY3_STDLIB_MODULES` and the `PY_STD_*` constants hold python
    # standard-library sources; the table names each piece after the module.
    "crates/utiny-stdlib/src/py3_stdlib.rs": spec.Fix(
        names={
            "virtual_py3_stdlib_modules": "modules_registry",
            "py_std_dataclasses": "dataclasses_source",
            "py_std_functools": "functools_source",
            "py_std_heapq": "heapq_source",
            "py_std_itertools": "itertools_source",
            "py_std_json": "json_source",
            "py_std_math": "math_source",
            "py_std_operator": "operator_source",
        }
    ),
    "crates/utiny-stdlib/src/rust2024_stdlib.rs": spec.Fix(names={"supported_std_modules": "std_modules_registry"}),
    # utiny-frontend-cpreproc — `MAX_INCLUDE_DEPTH` heads the limit constants:
    # the piece is the limits module, the name the crate uses on disk.
    "crates/utiny-frontend-cpreproc/src/lib.rs": spec.Fix(
        names={"max_include_depth": "limits"},
        fields=spec.members(
        CondFrame="any_taken parent_active saw_else this_active",
        MacroDef="body origin params variadic",
        PpExprParser="file pos span toks",
        Preprocessor="direct_user_includes expansion_sites headers include_dirs include_edges included_headers "
            "line_origins macros output pragma_once",
        ),
        methods=spec.members(
        PpExprParser="parse_ternary",
        Preprocessor="eval_if_expr expand_text handle_define handle_include process_file",
        ),
    ),
    # utiny-frontends (phase-A pieces) — minilang constants must not name
    # pieces: `MINILANG_PROFILE`/`MAX_PARSE_DEPTH`/`PRIV_STRUCT_MARKER` are
    # values, the pieces are the profile table, parser limits and the marker.
    "crates/utiny-frontends/src/minilang/mod.rs": spec.Fix(names={"minilang_profile": "profile_table"}),
    "crates/utiny-frontends/src/minilang/parser.rs": spec.Fix(names={"max_parse_depth": "limits"}),
    "crates/utiny-frontends/src/minilang/check_lower.rs": spec.Fix(names={"priv_struct_marker": "sentinel"}),
    # utiny-frontend-minilang
    "crates/utiny-frontend-minilang/src/check_lower.rs": spec.Fix(
        names={"priv_struct_marker": "sentinel"},
        fields=spec.members(
        ExprResult="cascade_recorded decl_info poison_root ty",
        FnLowerer="blocks call_counter caller_canonical cur emit_ir env file fn_name next_slot op_counter "
            "ret_counter ret_ty scopes terminated",
        ImportedFnInfo="is_public params ret_ty symbol",
        LocalFnInfo="canonical_name file is_pub local_fn_idx name name_span param_names param_spans params ret_ty",
        LocalVar="decl_file decl_span is_param last_write_span poison_root read_count slot ty write_count",
        ModuleEnv="bag collect_facts facts import_idx_by_sym imported_fns imported_modules imported_struct_by_key "
            "imports_ir local_fn_by_name local_fns local_struct_by_name module_id private_imported_structs sources "
            "structs table",
        StructFieldInfo="name ty",
        StructInfo="display_name fields ir_id",
        ),
        methods=spec.members(
        ExprResult="error ok ok_ident",
        FnLowerer="alloc_slot attach_ident_typo_help check_call_args check_unused_scope emit_assign_mismatch "
            "emit_binop_error emit_cond_type_error emit_field_type_mismatch finish_block lookup_var lookup_var_mut "
            "lower_binary lower_block lower_call lower_expr lower_int_lit lower_stmt new_block push_inst "
            "record_cascade_once span switch_to",
        MiniType="is_integer is_numeric",
        ModuleEnv="ensure_import_fn import_dep_module ir_type push_diag resolve_type_ref snippet type_name",
        ),
        uses={"PRIV_STRUCT_MARKER"},
    ),
    "crates/utiny-frontend-minilang/src/parser.rs": spec.Fix(
        names={'max_parse_depth': 'limits'},

        fields=spec.members(
        Parser="current_fn depth pos recovery_steps stmt_counter tokens",
        ),
        methods=spec.members(
        Parser="at_eof bump bump_recovery eat emit_syntax parse_block parse_expr parse_fn parse_item parse_or "
            "parse_primary parse_struct_lit parse_type_ref peek peek_at peek_next prev_end sync_stmt sync_top_level",
        ),
    ),
    # utiny-frontend-python
    "crates/utiny-frontend-python/src/checker.rs": spec.Fix(
        fields=spec.members(
        FuncContext="in_try_catches is_generator return_span return_type",
        ModuleChecker="all_exports func_stack imported_funcs in_class_protocol is_entry pm proj scopes",
        ProjectChecker="bag classes entry_module mod_exports mod_funcs module_edges modules needed_stdlib "
            "resolved_imports stdlib_enabled",
        Scope="all_assigned bindings globals kind nonlocals type_params",
        VarBinding="ann_span annotated const_seq_len decl_span is_import is_param mutated reads ty",
        ),
        methods=spec.members(
        ModuleChecker="bind_var check_annotated_value check_assign_target check_binop_types check_call_against_sig "
            "check_classdef check_comprehension check_expr check_fstring_part check_funcdef check_stmt "
            "check_stmt_list cur_scope cur_scope_mut current_type_params emit_type_error "
            "emit_unused_imports_warning infer_expr_quick is_bound_in_user_scopes known_const_seq_len "
            "mark_var_mutated resolve_name_read try_catches_exception",
        ProjectChecker="build_func_sig check_module collect_class_meta collect_module_declarations "
            "detect_import_cycles is_compatible parse_type_expr push_import_not_found push_unsupported "
            "record_import_target solve_all_mros topo_sort_modules",
        ),
    ),
    "crates/utiny-frontend-python/src/lexer.rs": spec.Fix(
        fields=spec.members(
        Lexer="at_line_start base_offset bytes emitted_on_line indent_spans indent_stack indent_style paren_depth "
            "pos src tokens",
        ),
        methods=spec.members(
        Lexer="err_indent err_lex lex_ident lex_number lex_punct peek peek_at read_hex_digits run scan_bytes_body "
            "scan_str_body span try_lex_string_or_prefix",
        ),
    ),
    "crates/utiny-frontend-python/src/lower.rs": spec.Fix(
        names={'builtins_module': 'builtins'},

        fields=spec.members(
        ClassSite="alloc_index cid",
        FnCtx="cell_index class_mode cur_file cur_span enclosing_class env_local env_n_cells env_ptr_ty fb "
            "finally_stack globals gstate loop_stack module_idx packet_ty prog ptr_ptr_dyn self_name site_key types",
        FnSite="body enclosing_class fn_index ir_name is_generator module_idx parent scope span step_index",
        FuncFacts="assigned globals nonlocals reads",
        GenState="args_local gen_local next_yield resume_blocks temp_free temp_next",
        ParamLayout="canonical has_defaults has_kw_defaults has_kwarg has_vararg kwonly_names n_defaults pos_names "
            "posonly simple",
        ProgView="anon_site class_alloc def_site env3_ptr_ty intrinsics module_ids module_is_pkg packet_ty "
            "ptr_ptr_dyn site_captured site_cells site_env site_env_ptr_ty site_param_flags site_params types",
        ScopeInfo="captured cell_index globals n_cells params",
        ),
        methods=spec.members(
        FnCtx="bool_const emit_assign_target emit_aug_assign emit_binop_fast emit_builtin_fetch emit_call "
            "emit_cell_read emit_cell_write_from_stack emit_class_def emit_comp_loop emit_compare emit_constant "
            "emit_expr emit_fast_call emit_for_loop emit_function_def emit_getitem_fast emit_global_read "
            "emit_helper_call emit_intrinsic emit_joined_str emit_list_display emit_make_closure emit_name_read "
            "emit_name_store emit_new_cell_from_stack emit_pending_finallies emit_py_call emit_raise_stop_iteration "
            "emit_set_gen_state emit_stmt emit_stmts emit_stop_iteration_check emit_subscript_key emit_truthy_local "
            "emit_try emit_with emit_yield_from emit_yield_value int_const null_const sp str_const t_load t_store "
            "temp_alloc temp_free",
        FuncFacts="new",
        ProgView="site_cell_index site_params",
        ),
    ),
    "crates/utiny-frontend-python/src/parser.rs": spec.Fix(
        names={'max_parse_depth': 'limits'},

        fields=spec.members(
        Parser="bag depth file max_recovery pos recovery_steps tokens",
        ),
        methods=spec.members(
        Parser="advance at_eof cur cur_span eat err_syntax expect expect_colon expect_ident "
            "parse_assign_or_expr_stmt parse_atom parse_bitor parse_call_arg_list parse_classdef "
            "parse_comprehensions parse_conditional parse_decorated parse_dict_or_set parse_expr parse_for "
            "parse_fstring_parts parse_funcdef parse_if parse_list_or_comp parse_mul parse_or parse_parameters "
            "parse_paren_expr parse_postfix parse_simple_stmt parse_simple_stmt_line parse_single_target "
            "parse_star_expressions parse_star_or_named_expr parse_star_targets parse_suite parse_try "
            "parse_type_params parse_while parse_with parse_yield peek peek_at prev_span sync_to_stmt",
        ),
    ),
    # utiny-frontend-cpp
    "crates/utiny-frontend-cpp/src/check.rs": spec.Fix(
        fields=spec.members(
        SwitchCtx="enum_variants has_default is_enum seen",
        ),
    ),
    "crates/utiny-frontend-cpp/src/lower.rs": spec.Fix(
        fields=spec.members(
        ClassLayout="fields ir_ty vptr_paths",
        FnBuilder="blocks exc_local loop_stack ret_count ret_ty scope_depth",
        FnSig="local_idx params results",
        LoopCtx="break_target continue_target scope_base",
        Lowerer="exports fn_sigs functions iface_tys import_map imports itables lambda_fns layouts module_id "
            "profile snapshot_id table target unit",
        ),
        methods=spec.members(
        FnBuilder="alloc_local declare emit goto lookup new new_block pop_scope push_scope seal sealed",
        Lowerer="algo_helper build_class_layout call_target class_id_of class_ty cleanup_thunk const_char_ptr_ty "
            "default_ctor drop_expr_result emit_cast emit_catch_match emit_exc_obj emit_format_value emit_itables "
            "emit_iter_struct emit_map_iter_value emit_scope_exits emit_shared_ctrl_load emit_shared_strong_adj "
            "emit_stream_write emit_throw emit_vec_iter_value emit_virtual_dtor emit_vptr_setup_for_var "
            "emit_vptr_setup_with exc_box_ty expr_has_control_flow extern_sig field_cpp_type_of field_ty_at "
            "field_type_of find_ctor_mangled finish_helper gen_accumulate_fn gen_binary_search_fn gen_bound_fn "
            "gen_copy_fn gen_count_fn gen_fill_fn gen_find_fn gen_nop_fn gen_reverse_fn gen_sort_fn iface_ty_for "
            "import_idx itable_for iter_pair_tys iter_parts_ty lambda_closure_ft lambda_fn_idx layout_fields "
            "lower_addr_of lower_arg_addr lower_assign lower_binary lower_call_args lower_construct lower_expr "
            "lower_field_access lower_function lower_iter_adj lower_lambda lower_lambda_body lower_module "
            "lower_post_incdec lower_stl_op lower_stl_store_local lower_stmt lower_store lower_store_local "
            "lower_unary lower_var_read lower_virtual_call map_zip_helper nominal params_of pointee_is_polymorphic "
            "primary_vptr_path ptr_ty s_dtor_for shared_ctrl_ptr_ty shared_ctrl_ty shared_deleter sorted_slot_order "
            "sp stash_expr stash_top stl_dtor_thunk synthesize_shared_helpers synthesize_stl_dtors ty vtable_thunk",
        ),
    ),
    "crates/utiny-frontend-cpp/src/parser.rs": spec.Fix(
        names={'max_parse_depth': 'limits'},

        fields=spec.members(
        DeclSpecs="is_constexpr is_explicit is_extern is_friend is_inline is_maybe_unused is_mutable is_static "
            "is_typedef is_virtual",
        Parser="bag in_extern_c known_types pos tokens",
        ),
        methods=spec.members(
        Parser="at_end consume_any_ident consume_ident_eq consume_kw consume_sym consume_template_gt cur_span "
            "enter_depth err_at err_here expect_ident expect_sym has_range_for_colon leave_depth "
            "looks_like_class_decl looks_like_param_list parse_add parse_arg_list parse_assignment parse_attributes "
            "parse_block_stmts parse_class_decl parse_decl_item parse_decl_specs parse_declarator parse_enum "
            "parse_expr parse_expr_no_comma parse_expr_qualified_name parse_for_stmt parse_func_tail parse_item "
            "parse_item_inner parse_items_until parse_lambda parse_param_list parse_postfix parse_ptr_ref_suffixes "
            "parse_qualified_name parse_stmt parse_stmt_inner parse_switch_stmt parse_template_arg_expr "
            "parse_template_args parse_template_params parse_try_stmt parse_type_expr parse_type_expr_base "
            "parse_typedef parse_unary parse_var_init_opt peek peek_at peek_ident peek_kw peek_sym prev_span "
            "skip_balanced_braces skip_balanced_parens_or_until_semi starts_like_type_for_template_arg "
            "sync_to_stmt_or_item try_parse_expr_template_args try_parse_local_decl",
        ),
    ),
    "crates/utiny-frontend-cpp/src/sema.rs": spec.Fix(
        names={'max_template_depth': 'limits'},

        methods=spec.members(
        Sema="eval_const_block eval_const_inner match_type_pattern qualify_segments register_builtin_stl "
            "register_free_function register_out_of_line_method try_instantiate_stl_template",
        ),
    ),
    # utiny-frontend-rust
    "crates/utiny-frontend-rust/src/borrowck.rs": spec.Fix(
        fields=spec.members(
        BorrowCk="fdef last_read locals loop_reenter prog ret_ty scopes state",
        Loan="borrow_span last_use_span mutable "
            "last_use place",
        FlowState="loans moved origins",
        LocalDecl="decl_span mutable name ty",
        MovedPart="move_span path",
        ),
        methods=spec.members(
        BorrowCk="call_by_value_args check_block check_expr check_loop check_not_moved check_not_moved_partial "
            "check_returned_ref check_stmt conflict_check_new_loan declare declare_pattern declare_pattern_locals "
            "emit error_borrow_conflict error_borrow_conflict_move find_conflicting_loan_at lookup method_self_kind "
            "origin_of_place pattern_binding_ids perform_move place_of pop_scope push_scope require_mut_place "
            "require_mut_place_impl scan_reads_block scan_reads_expr scopes_snapshot tick touch_loans ty_of "
            "use_local",
        FlowState="merge_branches",
        Place="display root_only "
            "overlaps",
        ),
    ),
    "crates/utiny-frontend-rust/src/exhaustiveness.rs": spec.Fix(
        fields=spec.members(
        MatrixRow="arm_span pats",
        ),
    ),
    "crates/utiny-frontend-rust/src/lower.rs": spec.Fix(
        fields=spec.members(
        FnLower="blocks cx drop_tys empty_iface_ty env fdef flag_slots loop_stack next_slot prog rec_depth "
            "ret_block ret_slot scopes slot_front_tys slot_ptr_tyids subst",
        GlueBuilder="blocks fl insts scratch",
        ),
        methods=spec.members(
        Cx="alloc_fn fn_index_for map_enum_ty map_iface_ty map_ty register_itable "
            "make_struct_type",
        FnLower="adapter_next_fn addr_of adjust_ptr_for_deref alloc_cell apply_coercion bind_pattern branch "
            "build_cmp_fn build_copied_next build_enumerate_next build_filter_next build_format_string "
            "build_rev_next build_take_skip_next build_zip_next call_target cmp_fn_for coercion_of const_bool "
            "const_i64 const_int const_string const_usize consumer_loop declare_local destructure_struct_pat "
            "display_value_of drop_glue_for drop_val_glue_for emit emit_cast emit_numeric_op emit_panic_str "
            "emit_zero_value eq_fn_for eval_stash expr_ty field_index_of jump load_scrut load_slot load_stash "
            "lower_adapter lower_assign lower_binary lower_block lower_builtin_call lower_call lower_closure_value "
            "lower_ctor_pattern_test lower_ctor_payload lower_debug_value lower_display_value lower_dyn_call "
            "lower_entry_compound_assign lower_entry_or_insert lower_expr lower_for_loop lower_if lower_if_let "
            "lower_index lower_iter_collect lower_iterator_method lower_lit lower_macro lower_map_get lower_map_key "
            "lower_match lower_method_call lower_option_combine lower_path_value lower_pattern_bindings "
            "lower_pattern_test lower_place_ptr lower_refcell_borrow lower_result_combine lower_slice_value "
            "lower_str_parse lower_struct_lit lower_try lower_unary lower_unwrap lower_while_let make_map_iterator "
            "make_slice_iterator make_str_bytes_iterator make_str_chars_iterator make_str_split_iterator mark_moved "
            "mark_reinit new_block new_cell_slot new_raw_slot place_ptr_of_receiver pop_scope ptr_ty_id push_scope "
            "register_drop_for register_refcell_release set_block slot_of slot_of_place store_into_place store_slot "
            "str_chars_next_fn str_split_next_fn struct_pattern_bindings term trait_method_fn_for "
            "trait_method_fn_sig ty_id wrap_any",
        GlueBuilder="drop_value emit finish",
        IterBuilder="branch emit field_ptr finish jump load_env_field new new_block new_raw_local ret set_block "
            "store_env_field",
        Lowerer="finish lower_closure_spec lower_default_method_spec lower_fn_instantiation",
        ),
    ),
    "crates/utiny-frontend-rust/src/macro_expand.rs": spec.Fix(
        names={'max_macro_depth': 'limits'},

        fields=spec.members(
        MacroDef="arms",
        MacroArm="pattern template",
        ),
    ),
    "crates/utiny-frontend-rust/src/parser.rs": spec.Fix(
        names={'max_parse_depth': 'limits'},

        fields=spec.members(
        Parser="depth file pending_gt pos tokens "
            "bag max_recovery_steps recovery_steps",
        ),
        methods=spec.members(
        Parser="advance at at_eof at_fn_start at_kw can_start_expr check_depth collect_delimited_tokens cur_origin "
            "cur_span eat eat_gt_in_generics eat_kw expect expect_ident looks_like_struct_literal parse_attr "
            "parse_block parse_call_args parse_closure_expr parse_enum_item parse_expr parse_expr_bp parse_fn_item "
            "parse_generic_args parse_generics parse_if_expr parse_impl_item parse_item parse_item_after_attrs "
            "parse_labeled_expr parse_match_expr parse_outer_attrs parse_pattern parse_pattern_mode "
            "parse_prefix_expr parse_single_pattern parse_single_pattern_inner parse_struct_item parse_trait_item "
            "parse_type_bounds parse_type_expr parse_type_expr_inner parse_type_path parse_use_tree "
            "parse_visibility parse_where_clause peek peek_n prev_end recover_to_item_boundary "
            "recover_to_stmt_boundary skip_balanced_group span_from syntax_error try_parse_expr_lit "
            "try_parse_pattern_lit",
        ),
    ),
    "crates/utiny-frontend-rust/src/sema.rs": spec.Fix(
        names={'prelude_mod': 'prelude'},

        methods=spec.members(
        FnChecker="bag_mut bind_err_here bound_trait_method canonicalize check_assign check_binary "
            "check_builtin_assoc_call check_call check_closure check_closure_call check_expr_inner "
            "check_field_access check_field_vis check_fn_call check_index check_item_vis check_macro_call "
            "check_match check_method_call check_path_expr check_pattern_mode check_pattern_with_scrut_mode "
            "check_prelude_method_call check_struct_lit check_struct_pattern check_trait_bounds check_try "
            "check_unary find_method_on_ty find_trait_default_on_ty find_trait_method_on_ty iterator_item_ty limits "
            "lookup_inherent_assoc prelude_fn refine_expr trait_method_lookup try_builtin_method "
            "try_iterator_method",
        Sema="canonicalize_path find_trait_by_name lookup_absolute_type make_bound_info register_enum register_fn "
            "register_impl register_struct register_trait register_uses",
        ),
    ),
    "crates/utiny-frontend-rust/src/types.rs": spec.Fix(
        methods=spec.members(
        CheckedCrate="has_explicit_trait_impl",
        ),
        no_globs={"mod_path"},
    ),
    # utiny-frontend-c
    "crates/utiny-frontend-c/src/c0.rs": spec.Fix(
        fields=spec.members(
        FunctionDecl="body file params signature span "
            "body_span",
        ProjectParser="file index tokens",
        Signature="return_type "
            "name params",
        Parameter="name span",
        ),
        methods=spec.members(
        Expr="span",
        FunctionDecl="is_entry",
        ProjectParser="at_end consume_keyword consume_symbol current_span error_at expect_ident expect_symbol new "
            "parse_block parse_declaration parse_local parse_statement peek_keyword reject_pointer_declarator",
        Token="span",
        ),
    ),
    "crates/utiny-frontend-c/src/c0/body.rs": spec.Fix(
        fields=spec.members(
        Local="declaration initialized slot",
        Lowerer="blocks current facts file function loops next_slot scopes symbols",
        Loop="breaks has_break "
            "next",
        ),
        methods=spec.members(
        Expr="can_branch",
        Lowerer="branch checked condition emit end error expression integer jump loop_statement new_block "
            "new_reachable_block require_local slot statement",
        ),
    ),
    "crates/utiny-frontend-c/src/c11/body.rs": spec.Fix(
        names={'max_parse_depth': 'limits'},

        fields=spec.members(
        BodyLowerer="addressed bag block_depth blocks cascade_recorded_in_expr current emit_ir env expr_depth facts "
            "file function index labels last_poison_root last_stmt_had_fallthrough_attr last_terminator_span loops "
            "next_slot recovery_steps return_type scopes source_len symbols tokens visible",
        Local="declaration definitely_null is_param is_static_or_global last_write_span null_assign_span "
            "poison_root read_count suppressed_unused ty write_count "
            "init is_stack_cell quals slot uninit_branch_span",
        LoopCtx="breaks continue_block has_break",
        ),
        methods=spec.members(
        BodyLowerer="alloc_slot alloc_slot_at_entry attach_ident_typo_help bind_poisoned_local branch "
            "check_escaping_local_return check_implicit_narrowing check_null_pointer_deref check_unused_scope "
            "consume_kw consume_sym current_or_new current_span decompose_value_lvalue emit emit_bitint_mask "
            "emit_explicit_cast emit_implicit_convert emit_scalar_to_bool emit_unary_arith emit_unwrap_enum end "
            "eval_sizeof_expr expect_ident expect_kw expect_sym expr_is_array_lvalue find_local find_local_mut "
            "get_or_create_label in_recovery_mode infer_generic_ctrl_type int_overflow jump lookup_local "
            "lower_addr_of lower_assignment lower_binary lower_call lower_call_args lower_condition lower_expr "
            "lower_expr_converted lower_expr_decayed lower_field_ptr_from_ptr lower_initializer lower_logical "
            "lower_ternary lower_unary lower_variadic_stdio_call lvalue_root_uses_memory merge_branch_inits "
            "new_block new_reachable_block parse_block parse_expr parse_expr_no_comma parse_initializer "
            "parse_local_decl parse_local_decl_with_attrs parse_postfix parse_statement peek peek_kw peek_sym "
            "poison_local_symbol push_diag push_warning record_suppressed_once recover_to_stmt_boundary "
            "register_local restore_inits snapshot_inits span",
        Expr="can_branch const_int_value span",
        Local="new",
        ),
    ),
    "crates/utiny-frontend-c/src/c11/mod.rs": spec.Fix(
        fields=spec.members(
        DeclParser="file globals index source_len tokens",
        ),
        methods=spec.members(
        DeclParser="at_end consume_sym current_span error_at expect_ident expect_sym new parse_top_level "
            "parse_typedef peek_kw peek_sym",
        ),
    ),
    # utiny-frontend-go
    "crates/utiny-frontend-go/src/go0.rs": spec.Fix(
        fields=spec.members(
        Expression="kind span ty",
        FunctionDecl="body file name params return_type",
        Local="slot ty "
            "declaration",
        Parser="blocks current_block cursor definitions emit_ir facts function indices loops next_slot return_type "
            "scopes",
        Token="span text "
            "ends_line",
        Cursor="file source_len tokens",
        LoopContext="break_blocks continue_block has_break",
        Parameter="name ty",
        ),
        methods=spec.members(
        Cursor="expect expect_identifier new peek "
            "consume error expect_type",
        Expression="boolean can_branch integer",
        FunctionDecl="duplicate parse",
        Parser="binding_error branch_on check_binary duplicate_binding_error emit emit_expression end_block "
            "function jump_to local lookup new_block new_local parse_assignment parse_call parse_condition "
            "parse_expression parse_loop_control parse_named_statement parse_operand parse_unary parse_var "
            "require_i32_range require_type type_error wrapping",
        ),
    ),
    "crates/utiny-frontend-go/src/go1/body.rs": spec.Fix(
        names={'max_parse_depth': 'limits'},

        fields=spec.members(
        Expr="kind multi span ty",
        FnLowerer="bag block_depth blocks captured_in_closure current_block cursor definitions emit_ir env escaped "
            "expr_depth facts function has_defer in_yield_range indices iota local_consts loops named_results "
            "next_select_site next_slot pending_label pkg_consts recover_block recovery_steps results scopes "
            "templates",
        Local="close_span declaration definitely_closed definitely_nil is_heap_cell is_named_result is_param "
            "nil_assign_span poison_root read_count slot ty",
        LoopCtx="breaks continue_block has_break label",
        ),
        methods=spec.members(
        Expr="can_branch concrete_ty error_expr is_poisoned poison_info",
        FnLowerer="attach_ident_typo_help bind_poisoned_local branch_on capture_select_case_body check_assignable "
            "check_binary check_builtin_complex check_builtin_real_imag check_conversion check_nil_deref "
            "check_unused_scope collect_lvalue_steps consume_type_with_generics declare_local emit emit_call "
            "emit_const emit_expr emit_logical emit_multi_expr emit_named_or_zero_return emit_unwrap_to_underlying "
            "emit_wrap_from_underlying end_block enrich_assign_diagnostic ensure_recover_block find_const "
            "find_local find_local_by_slot in_recovery_mode instantiate_generic_func_by_args jump_to lookup_local "
            "lower_instantiated_body mark_local_read mark_slot_read merge_nil_closed new_block new_local "
            "parse_block parse_block_contents parse_bracket_expr parse_call parse_call_arg_list "
            "parse_call_arg_list_variadic parse_closure_literal parse_composite_element parse_defer_stmt "
            "parse_deref_assign parse_expr parse_for parse_for_init parse_for_range parse_generic_call "
            "parse_generic_method_call parse_generic_type_instantiation parse_go_stmt parse_if parse_indirect_call "
            "parse_inline_stmt_slice parse_loop_control parse_map_literal parse_multi_assign_rest "
            "parse_named_statement parse_operand parse_postfix parse_postfix_step parse_primary "
            "parse_primary_non_paren parse_return parse_select parse_single_var_spec parse_statement "
            "parse_struct_literal parse_switch parse_unary parse_value_switch parse_var poison_local_symbol "
            "pop_scope_checked push_diag push_warning record_suppressed recover_to_stmt_boundary register_local "
            "register_local_full register_local_with_escape resolve_expr_type resolve_generic_func_ref "
            "resolve_type_slice_with_generics restore_nil_closed set_slot_closed set_slot_nil skip_failed_expr_tail "
            "snapshot_nil_closed span store_existing_local_from_stack store_lvalue store_new_local_from_stack "
            "try_parse_stdlib_intrinsic",
        Local="named_result param poisoned variable",
        ),
    ),
    "crates/utiny-frontend-go/src/go1/mod.rs": spec.Fix(
        fields=spec.members(
        ParsedFile="bytes file len tokens",
        RawConstDecl="expr_tokens file iota name ty_tokens",
        RawFuncTokens="all_tokens file file_bytes",
        RawTypeDecl="file is_alias name rhs_tokens",
        RawVarDecl="file init_tokens name ty_tokens",
        ),
        methods=spec.members(
        FunctionDecl="duplicate parse",
        GoTypeEnv="matches_interface_type_terms synthesize_method_wrapper",
        ),
    ),
# const-name gate: pieces are named after what they hold, not the constant
    "crates/utiny-frontend-minilang/src/lib.rs": spec.Fix(names={'minilang_profile': 'profile_table'}),

    # const-name gate: pieces are named after what they hold, not the constant
    "crates/utiny-frontend-python/src/pyrt.rs": spec.Fix(names={'py_core_rt': 'runtime_source'}),

    # const-name gate: pieces are named after what they hold, not the constant
    "crates/utiny-frontend-python/src/runtime.rs": spec.Fix(names={'cid_object': 'cid_objects'}),
}

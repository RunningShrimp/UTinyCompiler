use super::{
    C11Result, C11Type, C11TypeEnv, FunctionDecl, GlobalVarDecl, MAX_BY_VALUE_AGGREGATE_BYTES,
    Signature, Token, TokenKind, TypedefBinding, c11_error, c11_types_compatible,
    consume_declaration_attribute, consume_declaration_attribute_attrs, count_unsized_array_items,
    flex_member_elem_type, is_declaration_attribute_start, is_type_specifier_start,
    parse_array_suffixes, parse_c11_float_literal, parse_c11_int_literal, parse_c23_attributes,
    parse_const_i128, parse_declarator, parse_pointer_stars, parse_static_assert_decl,
    parse_type_specifier_with_quals,
};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use utiny_core::diagnostic::{Diagnostic, RelatedSpan, SourceSpan, find_similar_name};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_frontend_spi::facts::{AnalysisFacts, EntityKind};
use utiny_ir::v2::inst::{
    AsmOperandV2, BlockIrV2, CastMode, CompareOpV2, ComplexOp, FloatOp, FunctionIrV2,
    InstructionV2, IntOp, OverflowMode, TerminatorV2,
};
use utiny_ir::v2::types::Qualifiers;

mod addr_of_function_fn;
mod asm_goto_flow;
mod asm_memory_null_check_fn;
mod asm_operand_spill_fn;
mod block_extern_fn;
mod block_typedef_fn;
mod check_null_pointer_deref;
mod check_unused_scope;
mod condition_key_fn;
mod condition_mutation_fn;
mod const_int_value_fn;
mod emit_func_ptr_int_cast_fn;
mod emit_implicit_arithmetic_convert;
mod emit_implicit_convert;
mod emit_implicit_pointer_convert;
mod emit_unary_arith;
mod enum_scope_fn;
mod eval_alignof_expr;
mod eval_sizeof_expr;
mod expr_branch_fn;
mod expr_static_ty_fn;
mod flag_implications_fn;
mod flex_init_lower_fn;
mod flow_facts_fn;
mod fold_global_init_fn;
mod fold_global_init_ptr_fn;
mod global_init_chunk_fn;
mod global_init_flex_fn;
mod global_init_fn;
mod global_init_refs_fn;
mod goto_guard_fn;
mod guard_alias_fn;
mod guard_match_fn;
mod guard_scan_fn;
mod guard_snapshot_fn;
mod infer_generic_ctrl_fn;
mod init_flex_fn;
mod init_flow_fn;
mod init_tree_fn;
mod init_tree_insert_fn;
mod int128_guard_fn;
mod local;
mod loop_body_scan_fn;
mod loop_decl_scan_fn;
mod loop_first_iter_fn;
mod loop_gate_fn;
mod loop_init_fn;
mod loop_syntax_scan_fn;
mod lower_addr_builtin_fn;
mod lower_addr_of;
mod lower_addr_of_subscript_fn;
mod lower_aggregate_memory_input_fn;
mod lower_asm_memory_input_fn;
mod lower_assignment;
mod lower_binary;
mod lower_bitops_fn;
mod lower_bitops_swar_fn;
mod lower_branch_hint_fn;
mod lower_bswap_fn;
mod lower_call;
mod lower_expr;
mod lower_expr_decayed;
mod lower_field_ptr_from_ptr;
mod lower_i128_fn;
mod lower_i128_load_fn;
mod lower_i128_ops_fn;
mod lower_i128_ptr_fn;
mod lower_i128_shift_fn;
mod lower_impl_fn;
mod lower_initializer;
mod lower_initializer_list_fn;
mod merge_break_fn;
use init_tree_fn::InitTree;
mod lower_logical;
mod lower_mem_call_fn;
mod lower_overflow_detect_fn;
mod lower_overflow_fn;
mod lower_stdio_call_fn;
mod lower_stmt_expr_fn;
mod lower_transparent_union_fn;
mod lower_va_builtin_fn;
mod lower_varargs_call_fn;
mod lowerer_struct;
mod lvalue_root_uses_memory;
mod max_parse_depth;
mod order_globals_fn;
mod param_cells;
mod parse_asm_operands;
mod parse_asm_statement;
mod parse_block;
mod parse_expr;
mod parse_expr_builtins;
mod parse_local_decl_with_attrs;
mod parse_object_size_fn;
mod parse_offsetof_path_fn;
mod parse_postfix;
mod parse_statement;
mod parse_types_compatible_p_fn;
mod pointer_origin_apply_fn;
mod pointer_origin_capture_fn;
mod pointer_origin_cond_fn;
mod pointer_origin_interval_fn;
mod pointer_origin_snapshot_fn;
mod pointer_origin_types_fn;
mod post_null_clear_fn;
mod predicate_eval_fn;
mod predicate_label_fn;
mod predicate_path_fn;
mod preserved_guards_fn;
mod register_local;
mod shadow_facts_fn;
mod shadow_restore_fn;
mod shadow_save_fn;
mod slot_alloc_fn;
mod subscript_bounds_fn;
mod ternary_const_fn;
mod unsized_extern_binding_fn;
mod value_fact_fn;
mod value_refine_fn;

use asm_goto_flow::AsmGotoCtx;
use emit_unary_arith::{binary_op, int_width_bounds};
use flow_facts_fn::{IfFlowInput, guard_segments};
pub(super) use global_init_fn::build_global_init_function;
use goto_guard_fn::GotoEdgeSnap;
use guard_match_fn::{GuardEscapes, guard_escapes, guard_mentions};
use init_flow_fn::BranchMerge;
use local::{
    BinOp, Expr, InitDesig, InitDesigStep, InitItem, InitState, Local, LoopCtx, LvalueStep, UnaryOp,
};
use loop_init_fn::{LoopBodySummary, LoopCarry};
use lower_impl_fn::lower_impl;
use lowerer_struct::{BodyLowerer, FlagState, InitSnap, InitSnapEntry};
use max_parse_depth::{MAX_PARSE_DEPTH, collect_addressed_names};
pub(super) use max_parse_depth::{Symbols, lower_bag};
use pointer_origin_capture_fn::pointer_origins_enabled;
use pointer_origin_types_fn::{
    OriginFact, OriginSnap, OriginState, ParsedCondTag, ValueOrigin, parse_cond_tag,
};
use preserved_guards_fn::preserved_uninit_guards;
use shadow_save_fn::ShadowSave;
use slot_alloc_fn::SlotAllocator;
use value_fact_fn::ValueFact;

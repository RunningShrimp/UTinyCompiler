use super::{
    ConstDef, ConstValue, Cursor, FunctionDecl, GenericTemplates, Go1Result, GoStructDef,
    GoStructField, GoType, GoTypeEnv, MethodSigInfo, Token, align_up, go1_error,
    instantiate_generic_type_struct_with_templates, is_identifier, parse_go_array_len,
};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use utiny_base::diagnostic::{Diagnostic, RelatedSpan, SourceSpan, find_similar_name};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::numerics::{BigInt, ExactFloat};
use utiny_base::source::digest_bytes;
use utiny_frontend_spi::facts::{AnalysisFacts, EntityKind};
use utiny_frontend_spi::profiles::GO1_PROFILE;
use utiny_ir::v2::inst::{
    BlockIrV2, CastMode, CompareOpV2, ComplexOp, FloatOp, FunctionIrV2, InstructionV2, IntOp,
    OverflowMode, SelectCaseOp, StdlibBuiltinOp, TerminatorV2,
};
use utiny_ir::v2::types::{ChanDir, NominalId, StructFieldDef, TypeId, TypeKind};

mod capture_select_case_body;
mod check_assignable;
mod check_binary;
mod check_builtin_complex;
mod check_unused_scope;
mod collect_lvalue_steps;
mod const_overflow_fn;
mod consume_type_with_generics;
mod emit_expr;
mod emit_multi_expr;
mod expr;
mod expr_kind;
mod fold_binary_fn;
mod is_const_zero_fn;
mod local;
mod lower_function_bag_fn;
mod lower_function_impl_fn;
mod lower_instantiated_body;
mod max_parse_depth;
mod parse_call;
mod parse_call_arg_list;
mod parse_closure_literal;
mod parse_composite_element;
mod parse_defer_stmt;
mod parse_deref_assign;
mod parse_for;
mod parse_for_init;
mod parse_for_range;
mod parse_generic_call;
mod parse_generic_method_call;
mod parse_go_stmt;
mod parse_map_literal;
mod parse_multi_assign_rest;
mod parse_named_statement;
mod parse_postfix_step;
mod parse_primary_non_paren;
mod parse_return;
mod parse_select;
mod parse_single_var_spec;
mod parse_struct_literal;
mod parse_switch;
mod parse_unary;
mod register_local_with_escape;
mod resolve_generic_func_ref;
mod skip_failed_expr_tail;
mod store_lvalue;
mod validate_const_representable_fn;

use const_overflow_fn::const_overflow;
use expr::FnLowerer;
use expr_kind::{BinOp, ExprKind, GoLvalueStep, UnaryOp};
use fold_binary_fn::fold_binary;
use is_const_zero_fn::{
    binary_op, decode_go_rune, decode_go_string, is_const_zero, parse_go_number_literal,
    type_mismatch, unify_type_pattern,
};
use local::{ClosureEnvSpec, Expr, Local, LoopCtx};
pub(super) use lower_function_bag_fn::lower_function_bag;
use lower_function_impl_fn::lower_function_impl;
use max_parse_depth::{MAX_PARSE_DEPTH, collect_escaped_names};
pub(super) use max_parse_depth::{eval_const_tokens, infer_pkg_var_type};
use validate_const_representable_fn::{fold_unary, validate_const_representable};

//! Python 3.12+ AST -> `utiny.ir.v2` code generator (`SPEC-PY-001`, `ADR-017 §2.2-2.3`).
//!
//! Lowering strategy:
//! - Every Python value is a `DynValue`; every Python local is a heap-allocated cell inside a
//!   per-function closure environment struct (`[globals, registry, builtins, (defaults...),
//!   captured..., params..., locals..., (generator temp cells...)]`).
//! - All dynamic semantics (attribute/MRO resolution, operator dunders, calls, iteration,
//!   exceptions) are delegated to the `__py_rt` Python layer (`pyrt.rs`) and the
//!   `PY_BUILTINS_RUNTIME` library; the lower emits only control flow, cell/env management,
//!   native global reads, and structured exception plumbing (`TryPush`/`CatchValue`/`ThrowAt`).
//! - Generators are explicit state machines: the factory builds the shared env and a
//!   `CID_GENERATOR` object; the step function dispatches on `__state__` and resumes after
//!   each `yield` with all locals persisted in env cells.
//! - Exceptions travel as a structured `{exc: DynValue, display: String}` packet TypeId so
//!   uncaught tracebacks render the Python exception class name (`E-VM-UNCAUGHT-EXCEPTION`).

use super::ast::{
    Arguments, BinOp, ClassDef, CmpOp, Comprehension, Constant, Expr, ExprKind, FStringPart,
    FunctionDef, PyModule, Span, Stmt, StmtKind, UnaryOp,
};
use super::checker::{is_type_checking_guard, resolve_relative_module, stmts_contain_yield};
use super::runtime::{
    CID_FIRST_USER_CLASS, CID_MODULE, FnBuilder, IntrinsicTable, PyIrTypes, emit_all_intrinsics,
    emit_class_allocator, rt_span,
};
use std::collections::{BTreeMap, BTreeSet};
use utiny_core::diagnostic::SourceSpan;
use utiny_ir::v2::{
    BlockIrV2, CompareOpV2, DynBinaryOp, DynContainerOp, DynLiteral, DynUnaryOp, FunctionIrV2,
    InstructionV2, ProgramIrV2, TerminatorV2, TypeId, TypeKind, TypeTable,
};

mod bool_const;
mod builtins_module;
mod collect_expr_reads_fn;
mod collect_stmt_facts_fn;
mod discover_class_sites_fn;
mod discover_sites_in_expr_fn;
mod discover_sites_in_stmts_fn;
mod emit_aug_assign;
mod emit_class_def;
mod emit_expr;
mod emit_for_loop;
mod emit_fresh_frame_env_fn;
mod emit_helper_bind_fn;
mod emit_joined_str;
mod emit_list_display;
mod emit_main_fn;
mod emit_native_bind_fn;
mod emit_py_call;
mod emit_site_fn;
mod emit_stmt;
mod emit_subscript_key;
mod emit_try;
mod intrinsic_binding_fn;
mod lazy_partition_fn;
mod lower_program_fn;
mod prune_unreachable_fn;

pub use builtins_module::LowerModule;
use builtins_module::{
    BUILTINS_MODULE, ClassSite, FnBody, FnSite, FuncFacts, ParamLayout, ProgView, ScopeInfo,
    collect_target_names,
};
use collect_expr_reads_fn::collect_expr_reads;
use collect_stmt_facts_fn::collect_stmt_facts;
use discover_class_sites_fn::{
    FnCtx, GEN_TEMP_CELLS, GenState, Temp, analyze_site_facts, discover_class_sites,
    finalize_site_scope,
};
use discover_sites_in_expr_fn::discover_sites_in_expr;
use discover_sites_in_stmts_fn::discover_sites_in_stmts;
use emit_fresh_frame_env_fn::{emit_fresh_frame_env, emit_param_binding};
use emit_helper_bind_fn::{emit_helper_bind, emit_modinit};
use emit_main_fn::emit_main;
use emit_native_bind_fn::emit_native_bind;
use emit_site_fn::{emit_alloc_cell_range, emit_site};
use intrinsic_binding_fn::{aug_helper, fast_cmp_helper, intrinsic_binding, make_ctx};
use lazy_partition_fn::partition_lazy_functions;
pub use lower_program_fn::lower_program;
use prune_unreachable_fn::prune_unreachable_functions;

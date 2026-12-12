//! Multi-module binder, import/cycle resolver, C3 MRO solver, and PEP 484/604 gradual static type checker
//! for Python 3.12+ (`SPEC-PY-001 AC-PY-01, AC-PY-05, AC-PY-07`).

use super::ast::{
    BinOp, ClassDef, CmpOp, Constant, Expr, ExprKind, FStringPart, FunctionDef, PyModule, Span,
    Stmt, StmtKind, UnaryOp,
};
use std::collections::{BTreeMap, BTreeSet};
use utiny_core::diagnostic::{Diagnostic, RelatedSpan, SourceSpan, find_similar_name};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_stdlib::py3_stdlib::{is_unsupported_host_py3_module, is_virtual_py3_stdlib};

mod check_assign_target;
mod check_binop_types;
mod check_call_against_sig;
mod check_expr;
mod check_funcdef;
mod check_project_fn;
mod check_stmt;
mod collect_assigned_in_func_fn;
mod collect_class_meta;
mod known_const_seq_len;
mod parse_type_expr;
mod parsed_module;
mod py_builtins_table;
mod record_import_target;
mod resolve_name_read;
mod try_catches_exception;

use check_project_fn::ProjectChecker;
pub use check_project_fn::{check_project, resolve_relative_module};
pub use collect_assigned_in_func_fn::stmts_contain_yield;
use collect_assigned_in_func_fn::{
    collect_assigned_in_func, is_stub_body, stmt_always_terminates, stmts_always_terminate,
};
use known_const_seq_len::{
    base_expr_name, collect_exc_names, collect_target_names, eval_const_bool, eval_const_i64,
    is_const_zero, iter_elem_type, literal_seq_len, make_union,
};
pub use known_const_seq_len::{is_main_name_guard, is_type_checking_guard};
use parse_type_expr::ModuleChecker;
pub use parsed_module::{CheckOutput, ClassMeta, FuncSig, ParsedModule, PyType};
use parsed_module::{FuncContext, Scope, ScopeKind, UNSUPPORTED_BUILTINS, VarBinding};
use py_builtins_table::{BUILTIN_NAMES, KNOWN_CPYTHON_EXCEPTIONS_NOT_PROFILED};

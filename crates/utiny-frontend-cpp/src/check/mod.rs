//! ISO C++20/23 body checker: expressions, statements, overload resolution,
//! RAII analysis, and strict static checks (`SPEC-CPP-001`, `SPEC-CHECK-001`).

use super::ast::{Expr, ExprKind, FuncBody, FuncDecl, RangeForDecl, Stmt};
use super::lexer::Span;
use super::sema::{Sema, TemplateArgVal};
use super::types::{
    CheckedCatch, CheckedExpr, CheckedExprKind, CheckedFunc, CheckedLambda, CheckedParam,
    CheckedStmt, CheckedSwitchCase, CheckedVarDecl, CheckedVarInit, CppType, StlCallOp, StlKind,
    ValueCat,
};
use std::collections::{BTreeMap, BTreeSet};
use utiny_core::diagnostic::RelatedSpan;

mod base_init_plan;
mod check_function_fn;
mod check_globals_init;
mod ck;
mod range_for;
mod stmt;
mod structured_binding;
mod switch_stmt;
mod var_decl;
mod var_init;

pub use base_init_plan::check_all_bodies;
pub(crate) use base_init_plan::{
    AliasInfo, BaseInitPlan, Ck, DtorBasePlan, DtorFieldPlan, FieldInitPlan, SwitchCtx, VInfo,
};
use check_function_fn::check_function;
pub(crate) use check_globals_init::check_global_inits;
pub(crate) use ck::substitute_tparam;
pub(crate) use switch_stmt::{array_elem, deduce_auto, deduce_init_list};

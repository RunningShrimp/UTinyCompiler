//! Canonical C++20/23 semantic types, class/vtable metadata, deterministic mangling,
//! and checked AST structures shared between `sema.rs` and `lower.rs` (`SPEC-CPP-001`).

use super::ast::{Access, AssignOp, BinOp, OpKind, UnaryOp};
use super::lexer::Span;
use std::collections::{BTreeMap, BTreeSet};

mod checked_expr_kind;
mod checked_stmt;
mod sanitize_mangle_seg_fn;
mod value_cat;

pub use checked_expr_kind::CheckedExprKind;
pub use checked_stmt::{CheckedCatch, CheckedExpr, CheckedStmt, CheckedSwitchCase, StlCallOp};
use sanitize_mangle_seg_fn::sanitize_mangle_seg;
pub use sanitize_mangle_seg_fn::{
    BaseSubobject, CheckedFunc, CheckedLambda, CheckedParam, CheckedUnit, CheckedVarDecl,
    CheckedVarInit, ClassInfo, EnumInfo, FieldInfo, MethodInfo, StlKind, VTableSlot,
    mangle_function,
};
pub use value_cat::{CppType, ValueCat, mangle_qualified_ident};

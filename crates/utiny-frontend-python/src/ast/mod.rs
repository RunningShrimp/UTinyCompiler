//! Python 3.12+ AST (`SPEC-PY-001`).

use std::ops::Range;

mod comprehension;
mod span;

pub use comprehension::{BinOp, BoolOp, CmpOp, Comprehension, Constant, UnaryOp};
pub use span::{
    Alias, Arg, Arguments, ClassDef, ExceptHandler, Expr, ExprKind, FStringPart, FunctionDef,
    Keyword, PyModule, Span, Stmt, StmtKind, TypeParam, WithItem,
};

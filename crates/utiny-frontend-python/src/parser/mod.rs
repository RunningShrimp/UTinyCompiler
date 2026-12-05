//! Python 3.12+ recursive-descent & Pratt parser with bounded error recovery (`SPEC-PY-001 AC-PY-02`).

use super::ast::{
    Alias, Arg, Arguments, BinOp, BoolOp, ClassDef, CmpOp, Comprehension, Constant, ExceptHandler,
    Expr, ExprKind, FStringPart, FunctionDef, Keyword, PyModule, Span, Stmt, StmtKind, TypeParam,
    UnaryOp, WithItem,
};
use super::lexer::{Token, TokenKind, lex, lex_fragment, unescape_fstring_chunk};
use utiny_core::diagnostic::{Diagnostic, DiagnosticLimits, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;

mod max_parse_depth;
mod parse_assign_or_expr_stmt;
mod parse_atom;
mod parse_conditional;
mod parse_decorated;
mod parse_fstring_parts;
mod parse_if;
mod parse_list_or_comp;
mod parse_mul;
mod parse_simple_stmt;

pub use max_parse_depth::parse_module;
use max_parse_depth::{MAX_PARSE_DEPTH, Parser};

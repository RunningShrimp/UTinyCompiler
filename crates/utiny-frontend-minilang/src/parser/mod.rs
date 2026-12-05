//! Error-recovering recursive-descent parser for `minilang/0.1`.

use super::ast::{
    BinaryOp, BlockAst, CastTarget, Expr, ExprKind, FileAst, FnDecl, ImportDecl, Item, ParamAst,
    Stmt, StructDecl, StructFieldAst, StructLitField, TypeRef, UnaryOp,
};
use super::lexer::{Token, TokenKind, lex_file};
use std::ops::Range;
use utiny_core::diagnostic::{Diagnostic, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;

mod max_parse_depth;
mod parse_block;
mod parse_fn;
mod parse_item;
mod parse_or;
mod parse_primary;
mod parse_struct_lit;

pub use max_parse_depth::parse_file;
use max_parse_depth::{MAX_PARSE_DEPTH, Parser};

//! Rust 2024 Recursive-Descent + Pratt Expression Parser with bounded multi-error recovery.

use super::ast::{
    AssocTypeDecl, Attr, BinOp, Block, CrateFile, EnumItem, Expr, ExprKind, FieldDef, FieldPattern,
    FnItem, FnParam, GenericArg, GenericParam, GenericParamKind, Generics, ImplAssocItem, ImplItem,
    Item, ItemKind, LitExpr, MatchArm, PathSegment, Pattern, PatternKind, SelfKind, Stmt, StmtKind,
    StructItem, StructKind, TraitItem, TupleFieldDef, TypeBound, TypeExpr, TypeExprKind, TypePath,
    UnaryOp, UseTree, UseTreeKind, VariantDef, VariantKind, Visibility, WherePredicate,
};
use super::lexer::{MacroOrigin, Token, TokenKind, is_rust_keyword};
use std::sync::Arc;
use utiny_core::diagnostic::{Diagnostic, DiagnosticLimits, RelatedSpan, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;

mod at_fn_start;
mod looks_like_struct_literal;
mod max_parse_depth;
mod parse_call_args;
mod parse_enum_item;
mod parse_expr_bp;
mod parse_fn_item;
mod parse_item_after_attrs;
mod parse_matches_macro_args_fn;
mod parse_outer_attrs;
mod parse_prefix_expr;
mod parse_single_pattern_inner;
mod parse_type_expr_inner;
mod stmt_attr_dispatch;
mod try_parse_expr_lit;
mod try_parse_pattern_lit;

use max_parse_depth::Parser;
pub use max_parse_depth::parse_file;
pub use parse_matches_macro_args_fn::parse_matches_macro_args;
use try_parse_expr_lit::expr_is_block_like;
pub use try_parse_expr_lit::{
    VecMacroArgs, is_cfg_test_disabled, parse_macro_arg_exprs, parse_vec_macro_args,
};

//! Rust 2024 Abstract Syntax Tree (`rust2024/0.1`).

use super::lexer::{MacroOrigin, Token};
use std::sync::Arc;
use utiny_core::diagnostic::SourceSpan;

mod crate_file;
mod expr_kind;
mod type_expr;

pub use crate_file::{
    AssocTypeDecl, Attr, CrateFile, EnumItem, FieldDef, FnItem, FnParam, GenericArg, GenericParam,
    GenericParamKind, Generics, ImplAssocItem, ImplItem, Item, ItemKind, PathSegment, SelfKind,
    StructItem, StructKind, TraitItem, TupleFieldDef, TypeBound, TypePath, UseTree, UseTreeKind,
    VariantDef, VariantKind, Visibility, WherePredicate,
};
pub use expr_kind::{ExprKind, MatchArm};
pub use type_expr::{
    BinOp, Block, Expr, FieldPattern, LitExpr, Pattern, PatternKind, Stmt, StmtKind, TypeExpr,
    TypeExprKind, UnaryOp,
};

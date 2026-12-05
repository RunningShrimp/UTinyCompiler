//! ISO C++20/23 Abstract Syntax Tree (`SPEC-CPP-001`).

use super::lexer::{IntSuffix, Span};

mod expr_kind;
mod item;
mod translation_unit;

pub use expr_kind::ExprKind;
pub use item::{
    AssignOp, BinOp, CaptureDefault, CastKind, CatchClause, Expr, Item, LambdaCapture,
    RangeForDecl, Stmt, SwitchCase, UnaryOp,
};
pub use translation_unit::{
    Access, BaseSpec, ClassDecl, ClassKind, ClassMember, EnumVariant, FuncBody, FuncDecl, FuncName,
    MemberInit, OpKind, ParamDecl, QualifiedName, QualifiedSeg, TemplateArg, TemplateParam,
    TranslationUnit, TypeExpr, TypeExprKind, VarDecl, VarInit,
};

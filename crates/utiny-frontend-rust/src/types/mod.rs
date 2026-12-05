//! Semantic type system, symbol tables, and resolved HIR shared by `sema`, `borrowck`, and `lower`.

use super::ast::{Block, Expr, FnItem, Generics, Pattern, TypeExpr, Visibility};
use super::lexer::MacroOrigin;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;
use utiny_core::diagnostic::{Diagnostic, RelatedSpan, SourceSpan};

mod attach_macro_origin_fn;
mod checked_crate;
mod display_in;
mod implements_trait_id;
mod mod_path;
mod resolve_defaults;

pub use attach_macro_origin_fn::{attach_macro_origin, is_visible_from};
pub use checked_crate::CheckedCrate;
pub use display_in::{
    ConstDef, EnumDef, EnumVariantInfo, FnDef, ImplDef, ModuleScope, StructDef, StructFieldInfo,
    TraitBoundInfo, TraitDef, TraitMethodSig, UseBinding,
};
pub use implements_trait_id::{
    BuiltinMethod, Callee, collect_type_bindings, make_subst, ty_matches_impl_self,
};
pub use mod_path::{
    EnumId, FloatKind, FnId, ImplId, IntKind, IterKind, ModPath, StructId, TraitId, Ty, VarId,
};

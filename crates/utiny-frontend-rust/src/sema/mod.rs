//! Rust 2024 semantic analysis: module/visibility resolution, type checking, trait solving,
//! monomorphization requests, exhaustiveness hook-up and strict static warnings (`SPEC-RUST-001`).

use super::ast::{
    AssocTypeDecl, Attr, Block, CrateFile, EnumItem, Expr, ExprKind, FieldPattern, FnItem, FnParam,
    GenericArg, GenericParamKind, ImplAssocItem, ImplItem, Item, ItemKind, LitExpr, MatchArm,
    PathSegment, Pattern, PatternKind, SelfKind, Stmt, StmtKind, StructItem, StructKind, TraitItem,
    TypeBound, TypeExpr, TypeExprKind, TypePath, UseTree, UseTreeKind, VariantKind, Visibility,
};
use super::exhaustiveness::check_match_exhaustiveness;
use super::lexer::MacroOrigin;
use super::types::{
    BuiltinMethod, Callee, CheckedCrate, ConstDef, EnumDef, EnumId, EnumVariantInfo, FnDef, FnId,
    ImplDef, ImplId, IntKind, ModPath, ModuleScope, StructDef, StructFieldInfo, StructId,
    TraitBoundInfo, TraitDef, TraitId, TraitMethodSig, Ty, UseBinding, attach_macro_origin,
    is_visible_from, make_subst,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use utiny_core::diagnostic::{Diagnostic, DiagnosticLimits, RelatedSpan, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_stdlib::rust2024_stdlib::{
    is_supported_std_path, is_virtual_std_root, unsupported_host_std_reason,
};

mod build_modules;
mod canonicalize_path;
mod check_binary;
mod check_builtin_assoc_call;
mod check_closure_call;
mod check_expr_inner;
mod check_index;
mod check_macro_call;
mod check_method_call;
mod check_path_expr;
mod check_pattern_mode;
mod check_pattern_with_scrut_mode;
mod check_prelude_method_call;
mod check_struct_pattern;
mod const_eval_int_prog_pub_fn;
mod lookup_inherent_assoc;
mod lookup_local;
mod lookup_value_path;
mod mark_place_mutated;
mod prelude_mod;
mod prim_ty_fn;
mod prim_ty_simple_fn;
mod register_impl;
mod register_struct;
mod register_uses;
mod resolve_type_fn;
mod sema_2;
mod tail_may_be_unit_fn;
mod try_builtin_method;
mod try_iterator_method;
mod unify;

use canonicalize_path::{
    check_item_unsupported, flatten_use_tree, pattern_binding_name, pattern_is_mut,
};
pub use canonicalize_path::{parse_derives, pattern_is_mut_of, pattern_name_of};
pub use const_eval_int_prog_pub_fn::{can_coerce, const_eval_int_prog_pub};
use const_eval_int_prog_pub_fn::{
    const_eval_int_prog, pattern_is_refutable_shape, trait_is_super_of,
};
pub use lookup_inherent_assoc::BindMode;
use lookup_inherent_assoc::{lit_type, ty_contains_param};
use mark_place_mutated::refinement_compatible;
use prelude_mod::span_key;
pub use prelude_mod::{
    CrateRoot, PRELUDE_MOD, RustSourceFile, Sema, TypeRes, ValueRes, edit_distance, err_span,
    file_module_path, plan_crates, span_key_pub, unsupported_diag, warn_span,
};
pub use prim_ty_fn::{bind_err, bind_err_prog, const_eval_int};
use prim_ty_fn::{const_eval_usize, fill_infer_args, prim_ty, resolve_generic_args};
use prim_ty_simple_fn::{prim_ty_simple, resolve_type_pub_of};
pub use resolve_type_fn::resolve_type;
use sema_2::generic_args_of;
pub use sema_2::{BodyOut, FnChecker, LocalInfo};
pub use tail_may_be_unit_fn::collect_infer_bindings;
pub(crate) use tail_may_be_unit_fn::peel_refs_ty;
use tail_may_be_unit_fn::{cast_allowed, coerce_view, tail_may_be_unit};

//! ISO C++20/23 Semantic Analyzer: declarations, namespaces, classes, vtables,
//! templates (including class template partial specialization), constexpr, and virtual STL (`SPEC-CPP-001`).

use super::ast::*;
use super::lexer::{IntSuffix, Span};
use super::types::*;
use std::collections::{BTreeMap, BTreeSet};
use utiny_core::diagnostic::{Diagnostic, RelatedSpan, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;

mod collect_item;
mod emit_error_with_related;
mod eval_const_block;
mod eval_const_inner;
mod eval_const_vt;
mod instantiate_class_or_alias_template;
mod match_type_pattern;
mod max_template_depth;
mod register_concrete_class;
mod register_out_of_line_method;
mod resolve_named_type;
mod sema_2;

use max_template_depth::MAX_CONSTEXPR_STEPS;
pub use max_template_depth::{
    AliasTemplateDef, ClassTemplateDef, ConstVal, FreeFuncInfo, FuncTemplateDef, GenericLambdaDef,
    GlobalVarInfo, InstFrame, MAX_TEMPLATE_DEPTH, PendingFreeBody, PendingMethodBody, Sema,
    TemplateArgVal, check_unit,
};

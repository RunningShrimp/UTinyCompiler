//! Declarative `macro_rules!` expander with bounded recursion (<= 64) and source span provenance.

use super::lexer::{MacroOrigin, Token, TokenKind, is_rust_keyword};
use std::collections::BTreeMap;
use std::sync::Arc;
use utiny_core::diagnostic::{Diagnostic, RelatedSpan, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;

mod expand_template_fn;
mod expand_trees_fn;
mod match_fragment_fn;
mod max_macro_depth;
mod parse_macro_rules_def_fn;
mod parse_template_items_fn;

use expand_template_fn::expand_template;
use expand_trees_fn::expand_trees;
use match_fragment_fn::match_fragment;
use max_macro_depth::{Capture, FragKind, MacroArm, PatItem, RepOp, TmplItem, flatten_trees};
pub use max_macro_depth::{
    Delim, MAX_MACRO_DEPTH, MacroDef, TokenTree, expand_macros, is_builtin_macro,
};
use parse_macro_rules_def_fn::{as_rep_op, parse_macro_rules_def};
use parse_template_items_fn::{parse_template_items, try_expand_macro_def};

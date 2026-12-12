//! ISO C++20/23 Recursive-Descent Parser with multi-error recovery (`SPEC-CPP-001`).

use super::ast::*;
use super::lexer::{Span, Token, TokenKind};
use std::collections::BTreeSet;
use utiny_core::diagnostic::{Diagnostic, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;

mod max_parse_depth;
mod parse_assignment;
mod parse_attributes;
mod parse_class_decl;
mod parse_class_trailing_decl;
mod parse_condition_decl;
mod parse_decl_specs;
mod parse_expr_qualified_name;
mod parse_fnptr_type;
mod parse_for_stmt;
mod parse_func_tail;
mod parse_group_declarator;
mod parse_item_inner;
mod parse_item_kw_skips;
mod parse_operator_name;
mod parse_param_list;
mod parse_postfix;
mod parse_stmt_inner;
mod parse_template_arg_expr;
mod parse_template_params;
mod parse_type_expr_base;
mod parse_unary;
pub(super) mod promote_anon_fields;
mod try_parse_local_decl;

pub use max_parse_depth::parse_unit;
use max_parse_depth::{DeclSpecs, Parser};
use parse_expr_qualified_name::strip_declarator_ptr_ref;

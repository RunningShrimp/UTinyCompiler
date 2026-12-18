//! The C preprocessor of the C-family frontends: includes, macros,
//! conditional compilation and `CStandardMode` (`ADR-019`).

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::Path;
use utiny_core::diagnostic::{
    Diagnostic, DiagnosticLimits, DiagnosticResult, RelatedSpan, SourceSpan,
};
use utiny_core::diagnostic_bag::DiagnosticBag;

mod charge_work_fn;
mod collect_ident_words_fn;
mod emit_asm_hash_line_fn;
mod expand_text;
mod handle_define;
mod handle_define_va_rename;
mod join_invocation_fn;
mod limits;
mod pp_expr_parser;
#[cfg(test)]
mod pp_expr_parser_test;
mod pp_text_utils;
mod push_utf8_at_fn;
use push_utf8_at_fn::push_utf8_at;
mod process_file;
mod skip_pragma_operator_fn;
mod substitute_macro_body_fn;
mod tokenize_pp_expr_fn;
mod types;

pub use collect_ident_words_fn::attach_preproc_provenance;
use collect_ident_words_fn::emit_unused_include_warnings;
use handle_define_va_rename::rename_word;
use join_invocation_fn::{JoinCtx, JoinLineOutcome};
pub use limits::{
    CStandardMode, MAX_EXPANSION_WORK_BYTES, MAX_INCLUDE_DEPTH, MAX_MACRO_DEPTH,
    MAX_PREPROC_OUTPUT_BYTES, preprocess_unit, preprocess_unit_bag, preprocess_unit_bag_with_mode,
    preprocess_unit_bag_with_mode_and_forced, preprocess_unit_with_mode,
    preprocess_unit_with_mode_and_forced,
};
use limits::{CondFrame, MAX_MULTI_LINE_INVOCATION_LINES, MacroDef, Preprocessor};
pub use pp_expr_parser::c11_error;
use pp_expr_parser::pp_err;
use pp_text_utils::replace_counter_words;
use pp_text_utils::{
    normalize_rel_path, opens_kept_comment, parse_macro_args, resolve_defined_ops, skip_quoted,
    split_first_word, strip_comments_and_splice,
};
use skip_pragma_operator_fn::skip_pragma_operator;
use substitute_macro_body_fn::substitute_macro_body;
use tokenize_pp_expr_fn::{PpExprParser, tokenize_pp_expr};
pub use types::{DirectUserInclude, ExpansionSite, LineOrigin, MacroOrigin, PreprocessedUnit};

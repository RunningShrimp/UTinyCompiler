//! The C preprocessor of the C-family frontends: includes, macros,
//! conditional compilation and `CStandardMode` (`ADR-019`).

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::Path;
use utiny_core::diagnostic::{
    Diagnostic, DiagnosticLimits, DiagnosticResult, RelatedSpan, SourceSpan,
};
use utiny_core::diagnostic_bag::DiagnosticBag;

mod collect_ident_words_fn;
mod expand_text;
mod handle_define;
mod limits;
mod pp_expr_parser;
#[cfg(test)]
mod pp_expr_parser_test;
mod process_file;
mod skip_pragma_operator_fn;
mod substitute_macro_body_fn;
mod tokenize_pp_expr_fn;

pub use collect_ident_words_fn::attach_preproc_provenance;
use collect_ident_words_fn::emit_unused_include_warnings;
pub use limits::{
    CStandardMode, DirectUserInclude, ExpansionSite, LineOrigin, MAX_INCLUDE_DEPTH,
    MAX_MACRO_DEPTH, MAX_PREPROC_OUTPUT_BYTES, MacroOrigin, PreprocessedUnit, preprocess_unit,
    preprocess_unit_bag, preprocess_unit_bag_with_mode, preprocess_unit_with_mode,
};
use limits::{CondFrame, MacroDef, Preprocessor};
pub use pp_expr_parser::c11_error;
use pp_expr_parser::pp_err;
use skip_pragma_operator_fn::skip_pragma_operator;
use substitute_macro_body_fn::{
    normalize_rel_path, split_first_word, strip_comments_and_splice, substitute_macro_body,
};
use tokenize_pp_expr_fn::{PpExprParser, tokenize_pp_expr};

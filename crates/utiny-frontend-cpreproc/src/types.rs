//! Public result types of the C preprocessor: expansion provenance, line
//! origins and the preprocessed unit handed to the C11 frontends.

use std::collections::BTreeMap;
use std::ops::Range;

/// Where a macro was defined (name plus defining file and span).
#[derive(Debug, Clone)]
pub struct MacroOrigin {
    pub name: String,
    pub file: String,
    pub span: Range<usize>,
}

/// One macro expansion recorded during preprocessing: the expanded range in
/// the unit output plus the invocation site and the macro's origin.
#[derive(Debug, Clone)]
pub struct ExpansionSite {
    pub expanded_range: Range<usize>,
    pub call_file: String,
    pub call_span: Range<usize>,
    pub macro_origin: MacroOrigin,
}

/// Mapping from a range of the expanded output back to the original source.
#[derive(Debug, Clone)]
pub struct LineOrigin {
    pub expanded_range: Range<usize>,
    pub file: String,
    pub orig_range: Range<usize>,
}

/// A quoted `#include "..."` written directly in the user's unit.
#[derive(Debug, Clone)]
pub struct DirectUserInclude {
    pub include_name: String,
    pub resolved_path: String,
    pub directive_span: Range<usize>,
    pub expanded_range: Range<usize>,
}

/// Full result of preprocessing one translation unit.
#[derive(Debug, Clone)]
pub struct PreprocessedUnit {
    pub expanded: String,
    pub included_headers: Vec<String>,
    pub include_edges: Vec<(String, String)>,
    pub macro_defs: BTreeMap<String, MacroOrigin>,
    pub expansion_sites: Vec<ExpansionSite>,
    pub line_origins: Vec<LineOrigin>,
    pub direct_user_includes: Vec<DirectUserInclude>,
}

//! The C preprocessor of the C-family frontends: includes, macros,
//! conditional compilation and `CStandardMode` (`ADR-019`).

mod directives;
mod expr;
mod macro_expand;

pub use directives::{
    CStandardMode, DirectUserInclude, ExpansionSite, LineOrigin, MAX_INCLUDE_DEPTH,
    MAX_MACRO_DEPTH, MAX_PREPROC_OUTPUT_BYTES, MacroOrigin, PreprocessedUnit,
    attach_preproc_provenance, preprocess_unit, preprocess_unit_bag, preprocess_unit_bag_with_mode,
    preprocess_unit_bag_with_mode_and_forced, preprocess_unit_with_mode,
    preprocess_unit_with_mode_and_forced,
};
pub use expr::c11_error;

//! The frontend SPI: the `LanguageFrontend` contract, the analysis facts,
//! and the dependency-graph helpers every frontend shares (`SPEC-SPI-001`,
//! `ADR-014`, `ADR-015`, `ADR-019`).

use std::ops::Range;

use utiny_base::diagnostic::{Diagnostic, SourceSpan};

pub mod facts;
pub mod graph;
pub mod profiles;
pub mod spi;

/// Builds the `E-UNSUPPORTED-FEATURE` diagnostic that names `feature` at `range` of `file`.
pub fn unsupported_feature(
    file: &str,
    range: Range<usize>,
    feature: &str,
    message: &str,
    help: &str,
) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config("E-UNSUPPORTED-FEATURE", message, help);
    diagnostic.category = "unsupported_feature".to_owned();
    diagnostic.stage = "parse".to_owned();
    diagnostic.primary = Some(Box::new(SourceSpan {
        file: file.to_owned(),
        start: range.start,
        end: range.end,
    }));
    diagnostic.constraint_id = Some(feature.to_owned());
    diagnostic
}

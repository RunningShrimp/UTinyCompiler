//! Unified frontend diagnostic helpers delegating to `utiny-base` (single source of truth).

use utiny_base::diagnostic::{Diagnostic, SourceSpan, find_similar_name, levenshtein_distance};

/// Single-source-of-truth Levenshtein edit distance delegated to `utiny-base`.
pub fn edit_distance(a: &str, b: &str) -> usize {
    levenshtein_distance(a, b)
}

/// Suggests the closest identifier from `candidates` using `utiny-base`'s distance policy.
pub fn suggest_identifier<'a>(
    target: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    find_similar_name(target, candidates)
}

/// Formats a consistent `"did you mean `{suggestion}`?"` suffix when present.
pub fn did_you_mean_message(suggestion: Option<&str>) -> String {
    match suggestion {
        Some(name) => format!("did you mean `{name}`?"),
        None => String::new(),
    }
}

/// Constructs a syntax-stage diagnostic with a source span.
pub fn syntax_error(
    code: &str,
    message: impl Into<String>,
    span: SourceSpan,
    help: impl Into<String>,
) -> Box<Diagnostic> {
    Diagnostic::user_source_with_span(code, "parse", message, span, help)
}

/// Constructs a bind-stage diagnostic with a source span.
pub fn bind_error(
    code: &str,
    message: impl Into<String>,
    span: SourceSpan,
    help: impl Into<String>,
) -> Box<Diagnostic> {
    Diagnostic::user_source_with_span(code, "bind", message, span, help)
}

/// Constructs a type-check-stage diagnostic with a source span.
pub fn type_error(
    code: &str,
    message: impl Into<String>,
    span: SourceSpan,
    help: impl Into<String>,
) -> Box<Diagnostic> {
    Diagnostic::user_source_with_span(code, "type_check", message, span, help)
}

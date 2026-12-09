//! NDJSON serialization for the pure diagnostic stream (`json` / `json-compact`).

use serde_json::Value;
use std::collections::BTreeMap;
use utiny_driver::diagnostics::Diagnostic;

use super::error_format::render_diagnostic_into;

/// Render diagnostics as NDJSON, one schema-shaped line per diagnostic.
///
/// `compact` (the `json-compact` format) omits the multi-line `rendered`
/// payload by serializing it as an empty string, keeping every other field
/// identical to `json`. When the batch was truncated by `--max-errors` or
/// cascade suppression is active, a final schema-shaped `N-DIAG-TRUNCATED`
/// note line carries the totals so machine consumers see the same limits the
/// `human` renderer reports.
pub fn render_json(
    diagnostics: &[Diagnostic],
    sources: &BTreeMap<String, String>,
    suppressed_cascade_count: usize,
    truncated_total: Option<usize>,
    compact: bool,
) -> String {
    let mut out = String::new();
    for diag in diagnostics {
        let mut rendered = String::new();
        if !compact {
            render_diagnostic_into(&mut rendered, diag, sources);
        }
        let pure = diag.to_pure_json(sources, rendered);
        let line = serde_json::to_string(&pure).expect("pure diagnostic json is serializable");
        out.push_str(&line);
        out.push('\n');
    }
    if truncated_total.is_some() || suppressed_cascade_count > 0 {
        let note = truncation_note_line(
            diagnostics.len(),
            suppressed_cascade_count,
            truncated_total,
            compact,
        );
        out.push_str(&note);
        out.push('\n');
    }
    out
}

/// The schema-shaped `N-DIAG-TRUNCATED` meta note as one NDJSON line.
fn truncation_note_line(
    shown: usize,
    suppressed_cascade_count: usize,
    truncated_total: Option<usize>,
    compact: bool,
) -> String {
    let total = truncated_total.unwrap_or(shown);
    let mut message = format!("showing {shown} of {total} total diagnostic(s)");
    if suppressed_cascade_count > 0 {
        message.push_str(&format!(
            " ({suppressed_cascade_count} cascade error(s) suppressed)"
        ));
    }
    let rendered = if compact {
        String::new()
    } else {
        format!("note[N-DIAG-TRUNCATED]: {message}\n")
    };
    let note = serde_json::json!({
        "code": "N-DIAG-TRUNCATED",
        "level": "note",
        "stage": "project_input",
        "message": message,
        "spans": [],
        "expected": Value::Null,
        "actual": Value::Null,
        "help": [],
        "note": [],
        "suggestion": Value::Null,
        "rendered": rendered,
    });
    serde_json::to_string(&note).expect("truncation note json is serializable")
}

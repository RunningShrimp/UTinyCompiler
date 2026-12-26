//! Pure-ASCII deterministic `rustc`-style diagnostic renderer (`short`, `human`, `json`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde_json::Value;
use utiny_driver::diagnostics::{
    Diagnostic, DiagnosticLocation, DiagnosticSuggestion, LineIndex, RelatedSpan,
};

const TAB_WIDTH: usize = 4;
const INLINE_RELATED_MAX_LINE_DIST: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ErrorFormat {
    Short,
    #[default]
    Human,
    Json,
    JsonCompact,
}

pub fn render_by_format(
    format: ErrorFormat,
    diagnostics: &[Diagnostic],
    sources: &BTreeMap<String, String>,
    suppressed_cascade_count: usize,
    truncated_total: Option<usize>,
) -> String {
    match format {
        ErrorFormat::Short => render_short(diagnostics, sources),
        ErrorFormat::Human => render_human(
            diagnostics,
            sources,
            suppressed_cascade_count,
            truncated_total,
        ),
        ErrorFormat::Json => render_json(
            diagnostics,
            sources,
            suppressed_cascade_count,
            truncated_total,
            false,
        ),
        ErrorFormat::JsonCompact => render_json(
            diagnostics,
            sources,
            suppressed_cascade_count,
            truncated_total,
            true,
        ),
    }
}

pub fn render_short(diagnostics: &[Diagnostic], sources: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    for diag in diagnostics {
        if let Some(span) = &diag.primary {
            let loc = diag.location.clone().or_else(|| {
                sources
                    .get(&span.file)
                    .map(|src| LineIndex::from_str(src).location(src, span.start, span.end))
            });
            if let Some(l) = loc {
                let _ = writeln!(
                    out,
                    "{}:{}:{}: {}[{}]: {}",
                    span.file, l.line, l.column, diag.severity, diag.code, diag.message
                );
            } else {
                let _ = writeln!(
                    out,
                    "{}:1:1: {}[{}]: {}",
                    span.file, diag.severity, diag.code, diag.message
                );
            }
        } else {
            let _ = writeln!(out, "{}[{}]: {}", diag.severity, diag.code, diag.message);
        }
    }
    out
}

pub fn render_human(
    diagnostics: &[Diagnostic],
    sources: &BTreeMap<String, String>,
    suppressed_cascade_count: usize,
    truncated_total: Option<usize>,
) -> String {
    if diagnostics.is_empty() && suppressed_cascade_count == 0 && truncated_total.is_none() {
        return String::new();
    }

    let mut out = String::new();
    for (idx, diagnostic) in diagnostics.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        render_diagnostic_into(&mut out, diagnostic, sources);
    }

    let error_count = diagnostics.iter().filter(|d| d.is_error()).count();
    let warning_count = diagnostics.iter().filter(|d| d.is_warning()).count();

    if error_count > 0
        || warning_count > 0
        || suppressed_cascade_count > 0
        || truncated_total.is_some()
    {
        if !out.is_empty() {
            out.push('\n');
        }
        if error_count > 0 {
            let err_word = if error_count == 1 { "error" } else { "errors" };
            let _ = write!(
                out,
                "error: aborting due to {error_count} previous {err_word}"
            );
            if warning_count > 0 {
                let warn_word = if warning_count == 1 {
                    "warning"
                } else {
                    "warnings"
                };
                let _ = write!(out, "; {warning_count} {warn_word} emitted");
            }
        } else if warning_count > 0 {
            let warn_word = if warning_count == 1 {
                "warning"
            } else {
                "warnings"
            };
            let _ = write!(out, "warning: {warning_count} {warn_word} emitted");
        }
        if suppressed_cascade_count > 0 {
            let _ = write!(
                out,
                " ({suppressed_cascade_count} cascade error(s) suppressed)"
            );
        }
        if let Some(total) = truncated_total {
            let _ = write!(out, " (showing {} of {total} total)", diagnostics.len());
        }
        out.push('\n');

        if let Some(first) = diagnostics
            .iter()
            .find(|d| d.is_error())
            .or_else(|| diagnostics.first())
            && !first.code.is_empty()
        {
            let _ = writeln!(
                out,
                "For more information about an error, try `utiny --explain {}`.",
                first.code
            );
        }
    }

    out
}

/// Render diagnostics as NDJSON, one schema-shaped line per diagnostic.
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

fn render_diagnostic_into(
    out: &mut String,
    diagnostic: &Diagnostic,
    sources: &BTreeMap<String, String>,
) {
    let _ = writeln!(
        out,
        "{}[{}]: {}",
        diagnostic.severity, diagnostic.code, diagnostic.message
    );

    let mut inline_related: Vec<(&RelatedSpan, DiagnosticLocation)> = Vec::new();
    let mut separate_related: Vec<&RelatedSpan> = Vec::new();
    let mut macro_related: Vec<&RelatedSpan> = Vec::new();

    if let Some(span) = &diagnostic.primary {
        if let Some(src) = sources.get(&span.file) {
            let idx = LineIndex::from_str(src);
            let primary_loc = idx.location(src, span.start, span.end);

            for rel in diagnostic.related.iter() {
                if is_macro_related(rel) {
                    macro_related.push(rel);
                } else if rel.file == span.file {
                    let rel_loc = idx.location(src, rel.start, rel.end);
                    if rel_loc.line.abs_diff(primary_loc.line) <= INLINE_RELATED_MAX_LINE_DIST
                        && rel_loc.line == rel_loc.end_line
                    {
                        inline_related.push((rel, rel_loc));
                    } else {
                        separate_related.push(rel);
                    }
                } else {
                    separate_related.push(rel);
                }
            }

            render_primary_snippet(
                out,
                &span.file,
                src,
                &idx,
                &primary_loc,
                primary_inline_label(diagnostic).as_deref(),
                &inline_related,
            );
        } else {
            if let Some(loc) = &diagnostic.location {
                let _ = writeln!(out, " --> {}:{}:{}", span.file, loc.line, loc.column);
            } else {
                let _ = writeln!(out, " --> {}:{}..{}", span.file, span.start, span.end);
            }
            for rel in diagnostic.related.iter() {
                if is_macro_related(rel) {
                    macro_related.push(rel);
                } else {
                    separate_related.push(rel);
                }
            }
        }
    } else {
        for rel in diagnostic.related.iter() {
            if is_macro_related(rel) {
                macro_related.push(rel);
            } else {
                separate_related.push(rel);
            }
        }
    }

    for rel in separate_related {
        render_related_block(out, rel, sources, false);
    }
    for rel in macro_related {
        render_related_block(out, rel, sources, true);
    }

    if (diagnostic.primary.is_none()
        || diagnostic
            .primary
            .as_ref()
            .is_some_and(|s| !sources.contains_key(&s.file)))
        && let (Some(expected), Some(actual)) = (&diagnostic.expected, &diagnostic.actual)
    {
        let _ = writeln!(
            out,
            "  = note: expected `{}`, found `{}`",
            compact_value(expected),
            compact_value(actual)
        );
    }

    if let Some(sup) = diagnostic.suppressed_cascade_count.filter(|&n| n > 0) {
        let _ = writeln!(
            out,
            "  = note: suppressed {sup} cascade error(s) derived from this root cause"
        );
    }
    for note in diagnostic.note.iter() {
        if !note.is_empty() {
            let _ = writeln!(out, "  = note: {note}");
        }
    }
    for help in diagnostic.help.iter() {
        if !help.is_empty() {
            let _ = writeln!(out, "  = help: {help}");
        }
    }
    if let Some(suggestion) = &diagnostic.suggestion {
        let already_covered = diagnostic.help.iter().any(|h| {
            h == &suggestion.message
                || (!suggestion.replacement.is_empty() && h.contains(&suggestion.replacement))
        });
        if !already_covered {
            render_suggestion_line(out, suggestion);
        }
    }
}

fn render_primary_snippet(
    out: &mut String,
    file: &str,
    src: &str,
    idx: &LineIndex,
    primary_loc: &DiagnosticLocation,
    primary_label: Option<&str>,
    inline_related: &[(&RelatedSpan, DiagnosticLocation)],
) {
    let line_count = idx.line_count().max(1);
    let p_start = primary_loc.line.clamp(1, line_count);
    let p_end = primary_loc
        .end_line
        .clamp(p_start, (p_start + 3).min(line_count));

    let mut lines: BTreeSet<usize> = BTreeSet::new();
    let ctx_start = p_start.saturating_sub(1).max(1);
    let ctx_end = (p_end + 1).min(line_count);
    for line_no in ctx_start..=ctx_end {
        lines.insert(line_no);
    }
    for (_, rel_loc) in inline_related {
        lines.insert(rel_loc.line.clamp(1, line_count));
    }

    let max_line = lines.iter().copied().max().unwrap_or(1);
    let width = max_line.to_string().len().max(2);

    let _ = writeln!(
        out,
        "{:>width$}--> {}:{}:{}",
        "", file, primary_loc.line, primary_loc.column
    );
    let _ = writeln!(out, "{:>width$} |", "");

    let mut prev_line: Option<usize> = None;
    for line_no in lines {
        if prev_line.is_some_and(|prev| line_no > prev + 1) {
            let _ = writeln!(out, "...");
        }
        prev_line = Some(line_no);

        let raw_line = idx.line_text(src, line_no).unwrap_or("");
        let display_line = expand_tabs(raw_line);
        let _ = writeln!(out, "{line_no:>width$} | {display_line}");

        if line_no == p_start {
            let end_col =
                (primary_loc.end_line == primary_loc.line).then_some(primary_loc.end_column);
            let (pad, carets) = underline_padding_and_width(raw_line, primary_loc.column, end_col);
            let underline = "^".repeat(carets);
            if let Some(label) = primary_label {
                let _ = writeln!(
                    out,
                    "{:>width$} | {}{} {}",
                    "",
                    " ".repeat(pad),
                    underline,
                    label
                );
            } else {
                let _ = writeln!(out, "{:>width$} | {}{}", "", " ".repeat(pad), underline);
            }
        }

        for (rel, rel_loc) in inline_related {
            if rel_loc.line == line_no {
                let end_col = (rel_loc.end_line == rel_loc.line).then_some(rel_loc.end_column);
                let (pad, dashes) = underline_padding_and_width(raw_line, rel_loc.column, end_col);
                let _ = writeln!(
                    out,
                    "{:>width$} | {}{} {}",
                    "",
                    " ".repeat(pad),
                    "-".repeat(dashes),
                    rel.label
                );
            }
        }
    }

    let _ = writeln!(out, "{:>width$} |", "");
}

fn render_related_block(
    out: &mut String,
    rel: &RelatedSpan,
    sources: &BTreeMap<String, String>,
    is_macro: bool,
) {
    let prefix = if is_macro {
        "in expansion of macro: "
    } else {
        ""
    };

    if let Some(src) = sources.get(&rel.file) {
        let idx = LineIndex::from_str(src);
        let loc = idx.location(src, rel.start, rel.end);
        let line_count = idx.line_count().max(1);
        let line_no = loc.line.clamp(1, line_count);
        let width = line_no.to_string().len().max(2);

        let _ = writeln!(
            out,
            "{:>width$}::: {prefix}{}:{}:{}",
            "", rel.file, loc.line, loc.column
        );
        let _ = writeln!(out, "{:>width$} |", "");
        let raw_line = idx.line_text(src, line_no).unwrap_or("");
        let display_line = expand_tabs(raw_line);
        let _ = writeln!(out, "{line_no:>width$} | {display_line}");
        let end_col = (loc.end_line == loc.line).then_some(loc.end_column);
        let (pad, dashes) = underline_padding_and_width(raw_line, loc.column, end_col);
        let _ = writeln!(
            out,
            "{:>width$} | {}{} {}",
            "",
            " ".repeat(pad),
            "-".repeat(dashes),
            rel.label
        );
        let _ = writeln!(out, "{:>width$} |", "");
    } else if let Some(loc) = &rel.location {
        let _ = writeln!(
            out,
            "  ::: {prefix}{}:{}:{}: {}",
            rel.file, loc.line, loc.column, rel.label
        );
    } else {
        let _ = writeln!(
            out,
            "  ::: {prefix}{}:{}..{}: {}",
            rel.file, rel.start, rel.end, rel.label
        );
    }
}

fn render_suggestion_line(out: &mut String, suggestion: &DiagnosticSuggestion) {
    let escaped = escape_inline_snippet(&suggestion.replacement);
    if suggestion.message.is_empty() {
        let _ = writeln!(out, "  = help: try `{escaped}`");
    } else {
        let _ = writeln!(out, "  = help: {}", suggestion.message);
    }
}

fn primary_inline_label(diagnostic: &Diagnostic) -> Option<String> {
    match (&diagnostic.expected, &diagnostic.actual) {
        (Some(expected), Some(actual)) => Some(format!(
            "expected `{}`, found `{}`",
            compact_value(expected),
            compact_value(actual)
        )),
        (Some(expected), None) => Some(format!("expected `{}`", compact_value(expected))),
        (None, Some(actual)) => Some(format!("found `{}`", compact_value(actual))),
        (None, None) => None,
    }
}

fn compact_value(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn is_macro_related(rel: &RelatedSpan) -> bool {
    rel.kind.as_deref() == Some("macro_expansion")
        || rel.label.contains("macro")
        || rel.label.contains("expanded from")
}

fn expand_tabs(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut col = 0_usize;
    for ch in line.chars() {
        if ch == '\t' {
            let spaces = TAB_WIDTH - (col % TAB_WIDTH);
            for _ in 0..spaces {
                out.push(' ');
            }
            col += spaces;
        } else {
            out.push(ch);
            col += 1;
        }
    }
    out
}

fn visual_col_for_char_index(raw_line: &str, char_index_0based: usize) -> usize {
    let mut col = 0_usize;
    for (i, ch) in raw_line.chars().enumerate() {
        if i >= char_index_0based {
            break;
        }
        if ch == '\t' {
            col += TAB_WIDTH - (col % TAB_WIDTH);
        } else {
            col += 1;
        }
    }
    let char_count = raw_line.chars().count();
    if char_index_0based > char_count {
        col += char_index_0based - char_count;
    }
    col
}

fn underline_padding_and_width(
    raw_line: &str,
    col_1based: usize,
    end_col_1based: Option<usize>,
) -> (usize, usize) {
    let start_idx = col_1based.saturating_sub(1);
    let pad = visual_col_for_char_index(raw_line, start_idx);
    let width = match end_col_1based {
        Some(end_c) if end_c > col_1based => {
            let end_idx = end_c.saturating_sub(1);
            let end_vis = visual_col_for_char_index(raw_line, end_idx);
            end_vis.saturating_sub(pad).max(1)
        }
        _ => 1,
    };
    (pad, width)
}

fn escape_inline_snippet(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::{Value, json};
    use utiny_driver::diagnostics::{
        Applicability, Diagnostic, DiagnosticSuggestion, RelatedSpan, SourceSpan,
    };

    use crate::render::{render_human, render_json, render_short};

    #[test]
    fn renders_pure_rustc_human_short_and_json_formats() {
        let src = "package main\nfunc main() {\n    var a int32 = 1\n    var b float32 = a\n}\n";
        let mut sources = BTreeMap::new();
        sources.insert("main.go".to_owned(), src.to_owned());

        let a_start = src.find("a int32").unwrap();
        let rhs_a = src.rfind("a\n").unwrap();
        let mut diag = *Diagnostic::user_source_with_span(
            "E-TYPE-ASSIGN",
            "type_check",
            "mismatched types",
            SourceSpan {
                file: "main.go".to_owned(),
                start: rhs_a,
                end: rhs_a + 1,
            },
            "convert explicitly: `float32(a)`",
        );
        diag.expected = Some(Box::new(json!("float32")));
        diag.actual = Some(Box::new(json!("int32")));
        diag.related.push(RelatedSpan::new(
            "main.go",
            a_start,
            a_start + 1,
            "`a` has type `int32`",
        ));
        diag.suggestion = Some(Box::new(DiagnosticSuggestion {
            message: "convert explicitly: `float32(a)`".to_owned(),
            file: "main.go".to_owned(),
            byte_start: rhs_a,
            byte_end: rhs_a + 1,
            replacement: "float32(a)".to_owned(),
            applicability: Applicability::MachineApplicable,
        }));

        let human = render_human(&[diag.clone()], &sources, 0, None);
        assert!(human.starts_with("error[E-TYPE-ASSIGN]: mismatched types\n"));
        assert!(human.contains("--> main.go:4:21"));
        assert!(human.contains("^ expected `float32`, found `int32`"));
        assert!(human.contains("- `a` has type `int32`"));
        assert!(human.contains("error: aborting due to 1 previous error"));
        assert!(human.contains("utiny --explain E-TYPE-ASSIGN"));
        assert!(!human.contains("[category="));
        assert!(!human.contains("fingerprint="));

        let short = render_short(&[diag.clone()], &sources);
        assert_eq!(
            short,
            "main.go:4:21: error[E-TYPE-ASSIGN]: mismatched types\n"
        );

        let json_out = render_json(&[diag], &sources, 0, None, false);
        let parsed: Value = serde_json::from_str(json_out.trim()).unwrap();
        assert_eq!(parsed["code"], "E-TYPE-ASSIGN");
        assert_eq!(parsed["level"], "error");
        assert_eq!(parsed["stage"], "type_check");
        assert_eq!(parsed["expected"], "float32");
        assert_eq!(parsed["actual"], "int32");
        assert!(parsed.get("request_id").is_none());
        assert!(parsed.get("action_plan").is_none());
    }
}

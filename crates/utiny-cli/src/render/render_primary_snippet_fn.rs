use super::*;

pub(super) fn render_primary_snippet(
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

pub(super) fn render_related_block(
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

pub(super) fn render_suggestion_line(out: &mut String, suggestion: &DiagnosticSuggestion) {
    let escaped = escape_inline_snippet(&suggestion.replacement);
    if suggestion.message.is_empty() {
        let _ = writeln!(out, "  = help: try `{escaped}`");
    } else {
        let _ = writeln!(out, "  = help: {}", suggestion.message);
    }
}

pub(super) fn primary_inline_label(diagnostic: &Diagnostic) -> Option<String> {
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

pub(super) fn compact_value(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub(super) fn is_macro_related(rel: &RelatedSpan) -> bool {
    rel.kind.as_deref() == Some("macro_expansion")
        || rel.label.contains("macro")
        || rel.label.contains("expanded from")
}

pub(super) fn expand_tabs(line: &str) -> String {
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

pub(super) fn visual_col_for_char_index(raw_line: &str, char_index_0based: usize) -> usize {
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

pub(super) fn underline_padding_and_width(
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

pub(super) fn escape_inline_snippet(s: &str) -> String {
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

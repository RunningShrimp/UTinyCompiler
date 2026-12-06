use super::*;

pub(super) const TAB_WIDTH: usize = 4;

pub(super) const INLINE_RELATED_MAX_LINE_DIST: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ErrorFormat {
    Short,
    #[default]
    Human,
    Json,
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
        ErrorFormat::Json => render_json(diagnostics, sources),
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

pub fn render_json(diagnostics: &[Diagnostic], sources: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    for diag in diagnostics {
        let mut rendered = String::new();
        render_diagnostic_into(&mut rendered, diag, sources);
        let pure = diag.to_pure_json(sources, rendered);
        let line = serde_json::to_string(&pure).expect("pure diagnostic json is serializable");
        out.push_str(&line);
        out.push('\n');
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
        {
            if !first.code.is_empty() {
                let _ = writeln!(
                    out,
                    "For more information about an error, try `utiny --explain {}`.",
                    first.code
                );
            }
        }
    }

    out
}

pub(super) fn render_diagnostic_into(
    out: &mut String,
    diagnostic: &Diagnostic,
    sources: &BTreeMap<String, String>,
) {
    // Pure `rustc`-style headline: `error[CODE]: message`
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

    // Concise aligned expected/found note when no source snippet displayed them inline
    if diagnostic.primary.is_none()
        || diagnostic
            .primary
            .as_ref()
            .is_some_and(|s| !sources.contains_key(&s.file))
    {
        if let (Some(expected), Some(actual)) = (&diagnostic.expected, &diagnostic.actual) {
            let _ = writeln!(
                out,
                "  = note: expected `{}`, found `{}`",
                compact_value(expected),
                compact_value(actual)
            );
        }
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

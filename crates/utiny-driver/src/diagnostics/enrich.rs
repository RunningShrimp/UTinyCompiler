use std::collections::BTreeMap;

use serde_json::Value;
use utiny_base::diagnostic::{
    Applicability, Diagnostic, DiagnosticSuggestion, LineIndex, SourceSpan, SuggestionBuilder,
    stage_order,
};
use utiny_base::source::Snapshot;

pub(super) fn utf8_file_map(snapshot: &Snapshot) -> BTreeMap<String, String> {
    let mut files = BTreeMap::new();
    for file in &snapshot.files {
        if let Ok(text) = std::str::from_utf8(&file.bytes) {
            files.insert(file.logical_path.clone(), text.to_owned());
        }
    }
    files
}

pub(super) fn build_line_indices(
    files: &BTreeMap<String, String>,
) -> BTreeMap<&str, (&str, LineIndex)> {
    files
        .iter()
        .map(|(path, src)| (path.as_str(), (src.as_str(), LineIndex::from_str(src))))
        .collect()
}

pub(super) fn enrich_single(
    diagnostic: &mut Diagnostic,
    snapshot: &Snapshot,
    indices: &BTreeMap<&str, (&str, LineIndex)>,
    extra_suggestion: Option<DiagnosticSuggestion>,
    allow_builtin_type_assign: bool,
) {
    ensure_metadata_with_indices(diagnostic, indices);
    let chosen = extra_suggestion
        .or_else(|| suggest_builtin(diagnostic, snapshot, allow_builtin_type_assign));
    if diagnostic.suggestion.is_none() {
        if let Some(s) = chosen {
            if s.applicability == Applicability::MachineApplicable {
                diagnostic
                    .note
                    .retain(|n| !n.starts_with("no machine-applicable edit is offered"));
            }
            diagnostic.suggestion = Some(Box::new(s));
        }
    }
}

fn ensure_metadata_with_indices(
    diagnostic: &mut Diagnostic,
    indices: &BTreeMap<&str, (&str, LineIndex)>,
) {
    if let Some(loc) = diagnostic.primary.as_deref().and_then(|span| {
        indices
            .get(span.file.as_str())
            .map(|(src, idx)| idx.location(src, span.start, span.end))
    }) {
        diagnostic.location = Some(loc);
    }
    for rel in diagnostic.related.iter_mut() {
        if rel.location.is_none() {
            rel.location = indices
                .get(rel.file.as_str())
                .map(|(src, idx)| idx.location(src, rel.start, rel.end));
        }
    }
    if diagnostic.fingerprint.is_none() {
        diagnostic.fingerprint = Some(diagnostic.compute_fingerprint().0);
    }
    if diagnostic.root_cause_rank.is_none() {
        diagnostic.root_cause_rank = Some(stage_order(&diagnostic.stage));
    }
    if diagnostic.explain_id.is_none() {
        diagnostic.explain_id = Some(diagnostic.code.clone());
    }
}

fn snapshot_span_bytes<'a>(snapshot: &'a Snapshot, span: &SourceSpan) -> Option<&'a [u8]> {
    snapshot
        .files
        .iter()
        .find(|file| file.logical_path == span.file)
        .and_then(|file| file.bytes.get(span.start..span.end))
}

fn snapshot_span_str<'a>(snapshot: &'a Snapshot, span: &SourceSpan) -> Option<&'a str> {
    std::str::from_utf8(snapshot_span_bytes(snapshot, span)?).ok()
}

fn is_go_scalar_numeric(ty: &str) -> bool {
    matches!(
        ty,
        "int"
            | "int8"
            | "int16"
            | "int32"
            | "int64"
            | "uint"
            | "uint8"
            | "uint16"
            | "uint32"
            | "uint64"
            | "uintptr"
            | "byte"
            | "rune"
            | "float32"
            | "float64"
    )
}

fn is_ascii_ident(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn capitalize_first_ascii(s: &str) -> Option<String> {
    let first = *s.as_bytes().first()?;
    if !first.is_ascii_lowercase() {
        return None;
    }
    let mut out = String::with_capacity(s.len());
    out.push(first.to_ascii_uppercase() as char);
    out.push_str(&s[1..]);
    Some(out)
}

fn push_help_once(diagnostic: &mut Diagnostic, message: String) {
    if !diagnostic.help.iter().any(|existing| existing == &message) {
        diagnostic.help.push(message);
    }
}

fn suggest_return_semicolon(
    snapshot: &Snapshot,
    span: &SourceSpan,
) -> Option<DiagnosticSuggestion> {
    if snapshot_span_bytes(snapshot, span) != Some(b"}") {
        return None;
    }
    SuggestionBuilder::single_edit(
        snapshot,
        &span.file,
        span.start,
        span.start,
        ";",
        Applicability::MachineApplicable,
        "insert missing `;`",
    )
}

fn suggest_numeric_conversion(
    diagnostic: &mut Diagnostic,
    snapshot: &Snapshot,
    span: &SourceSpan,
    applicability: Applicability,
    title_prefix: &str,
) -> Option<DiagnosticSuggestion> {
    let expected = diagnostic.expected.as_deref().and_then(Value::as_str)?;
    let actual = diagnostic.actual.as_deref().and_then(Value::as_str)?;
    if expected == actual || !is_go_scalar_numeric(expected) || !is_go_scalar_numeric(actual) {
        return None;
    }
    let expr = snapshot_span_str(snapshot, span)?;
    if expr.trim().is_empty() || expr.contains('\n') {
        return None;
    }
    let replacement = format!("{expected}({expr})");
    let suggestion = SuggestionBuilder::single_edit(
        snapshot,
        &span.file,
        span.start,
        span.end,
        replacement.clone(),
        applicability,
        format!("{title_prefix}: `{replacement}`"),
    )?;
    push_help_once(diagnostic, format!("convert explicitly: `{replacement}`"));
    Some(suggestion)
}

fn suggest_unexported_import(
    diagnostic: &mut Diagnostic,
    snapshot: &Snapshot,
    span: &SourceSpan,
) -> Option<DiagnosticSuggestion> {
    let slice = snapshot_span_str(snapshot, span)?;
    if let Some((prefix, member)) = slice.rsplit_once('.') {
        if !is_ascii_ident(member) {
            return None;
        }
        let capitalized = capitalize_first_ascii(member)?;
        let member_start = span.start + prefix.len() + 1;
        let suggestion = SuggestionBuilder::single_edit(
            snapshot,
            &span.file,
            member_start,
            span.end,
            capitalized.clone(),
            Applicability::MaybeApplicable,
            format!("capitalize `{member}` to `{capitalized}`"),
        )?;
        push_help_once(
            diagnostic,
            format!(
                "exported identifiers start with an uppercase letter (try `{prefix}.{capitalized}`)"
            ),
        );
        return Some(suggestion);
    }
    if !is_ascii_ident(slice) {
        return None;
    }
    let capitalized = capitalize_first_ascii(slice)?;
    let suggestion = SuggestionBuilder::single_edit(
        snapshot,
        &span.file,
        span.start,
        span.end,
        capitalized.clone(),
        Applicability::MaybeApplicable,
        format!("capitalize `{slice}` to `{capitalized}`"),
    )?;
    push_help_once(
        diagnostic,
        format!("exported identifiers start with an uppercase letter (try `{capitalized}`)"),
    );
    Some(suggestion)
}

fn suggest_builtin(
    diagnostic: &mut Diagnostic,
    snapshot: &Snapshot,
    allow_builtin_type_assign: bool,
) -> Option<DiagnosticSuggestion> {
    let span = diagnostic.primary.clone()?;

    if diagnostic.constraint_id.as_deref() == Some("syntax.return_semicolon")
        || diagnostic.explain_id.as_deref() == Some("syntax.return_semicolon")
    {
        return suggest_return_semicolon(snapshot, &span);
    }

    if allow_builtin_type_assign
        && (diagnostic.code == "E-TYPE-ASSIGN"
            || diagnostic.explain_id.as_deref() == Some("type.assign.exact")
            || diagnostic.constraint_id.as_deref() == Some("go1/0.2.assign.exact-type"))
    {
        return suggest_numeric_conversion(
            diagnostic,
            snapshot,
            &span,
            Applicability::MachineApplicable,
            "convert explicitly",
        );
    }

    if diagnostic.code == "E-TYPE-ARGUMENT"
        || diagnostic.explain_id.as_deref() == Some("type.argument.exact")
    {
        return suggest_numeric_conversion(
            diagnostic,
            snapshot,
            &span,
            Applicability::MaybeApplicable,
            "convert argument explicitly",
        );
    }

    if diagnostic.code == "E-IMPORT-UNEXPORTED" {
        return suggest_unexported_import(diagnostic, snapshot, &span);
    }

    None
}

use super::*;

pub(super) fn build_suggestion(
    diagnostic: &Diagnostic,
    snapshot: &Snapshot,
) -> Option<DiagnosticSuggestion> {
    let span = diagnostic.primary.as_ref()?;

    if diagnostic.constraint_id.as_deref() == Some("minilang.syntax.semicolon") {
        return SuggestionBuilder::single_edit(
            snapshot,
            &span.file,
            span.start,
            span.start,
            ";",
            Applicability::MachineApplicable,
            "insert missing `;`",
        );
    }

    if diagnostic.code == "E-MINILANG-TYPE-ASSIGN" {
        let expected = diagnostic.expected.as_deref().and_then(|v| v.as_str())?;
        let actual = diagnostic.actual.as_deref().and_then(|v| v.as_str())?;
        if expected == actual
            || !crate::is_minilang_numeric(expected)
            || !crate::is_minilang_numeric(actual)
        {
            return None;
        }
        let expr_bytes = snapshot
            .files
            .iter()
            .find(|f| f.logical_path == span.file)
            .and_then(|f| f.bytes.get(span.start..span.end))?;
        let expr_text = std::str::from_utf8(expr_bytes).ok()?;
        if expr_text.trim().is_empty() || expr_text.contains('\n') {
            return None;
        }
        let replacement = format!("{expected}({expr_text})");
        return SuggestionBuilder::single_edit(
            snapshot,
            &span.file,
            span.start,
            span.end,
            replacement.clone(),
            Applicability::MachineApplicable,
            format!("convert explicitly: `{replacement}`"),
        );
    }

    None
}

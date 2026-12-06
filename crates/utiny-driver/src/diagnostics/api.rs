use super::enrich::{build_line_indices, enrich_single, utf8_file_map};
use super::*;

pub fn lookup_explain_rule(
    id: &str,
    language_profile: Option<&str>,
    extra_rules: &[ExplainRule],
) -> Option<ExplainRule> {
    let registry = build_explain_registry(extra_rules);
    registry.lookup(id, language_profile)
}

pub fn build_explain_registry(extra_rules: &[ExplainRule]) -> ExplainRegistry {
    let mut registry = core_explain_registry();
    for rule in extra_rules {
        let code_differs = rule.code != rule.explain_id;
        let code = rule.code.clone();
        let explain_id = rule.explain_id.clone();
        registry.merge_rule(rule.clone());
        if code_differs && registry.lookup(&code, None).is_none() {
            registry.register_alias(code, explain_id);
        }
    }
    registry
}

pub fn enrich_diagnostic(
    diagnostic: &mut Diagnostic,
    snapshot: &Snapshot,
    extra_suggestion: Option<DiagnosticSuggestion>,
) {
    let files = utf8_file_map(snapshot);
    let indices = build_line_indices(&files);
    enrich_single(diagnostic, snapshot, &indices, extra_suggestion, true);
}

pub fn enrich_diagnostics(
    diagnostics: &mut [Diagnostic],
    snapshot: &Snapshot,
    provider: impl Fn(&Diagnostic, &Snapshot) -> Option<DiagnosticSuggestion>,
) {
    enrich_diagnostics_for_profile(diagnostics, snapshot, None, provider);
}

pub fn enrich_diagnostics_for_profile(
    diagnostics: &mut [Diagnostic],
    snapshot: &Snapshot,
    profile: Option<&str>,
    provider: impl Fn(&Diagnostic, &Snapshot) -> Option<DiagnosticSuggestion>,
) {
    let files = utf8_file_map(snapshot);
    let indices = build_line_indices(&files);
    let allow_builtin_type_assign = profile != Some("go1/0.2");
    for diagnostic in diagnostics.iter_mut() {
        let extra = provider(diagnostic, snapshot);
        enrich_single(
            diagnostic,
            snapshot,
            &indices,
            extra,
            allow_builtin_type_assign,
        );
    }
}

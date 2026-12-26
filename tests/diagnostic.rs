use std::fs;

use utiny_compiler::{Applicability, Manifest, ProjectInput, Session};

#[test]
fn diagnostic_explain_returns_a_stable_rule_for_known_id() {
    let rule = Session::new()
        .explain("E-TYPE-ASSIGN", Some("go1/0.3"))
        .expect("known explain rule");

    assert_eq!(rule.explain_id, "E-TYPE-ASSIGN");
    assert!(!rule.rule.trim().is_empty());
    assert!(rule.applicable_profiles.iter().any(|p| p == "go1/0.3"));
    let rendered = rule.render_human();
    assert!(rendered.contains("E-TYPE-ASSIGN"));
}

#[test]
fn diagnostic_explain_reports_unknown_ids_without_fabricating_a_rule() {
    assert!(Session::new().explain("missing.rule", None).is_none());
}

#[test]
fn missing_c11_return_semicolon_suggestion_binds_to_captured_source() {
    let root = std::env::temp_dir().join(format!(
        "utiny-diagnostic-suggestion-{}",
        std::process::id()
    ));
    fs::create_dir_all(&root).unwrap();
    let source = "int main(void) { return 6 }";
    fs::write(root.join("main.c"), source).unwrap();
    let outcome = Session::new().check(&ProjectInput::from_manifest(
        root.clone(),
        Manifest {
            language_profile: "c11/0.3".to_owned(),
            target: "utiny-vm64-v2".to_owned(),
            files: vec!["main.c".to_owned()],
        },
    ));
    fs::remove_dir_all(root).unwrap();

    assert!(!outcome.ok);
    let [diagnostic] = outcome.diagnostics.as_slice() else {
        panic!(
            "expected one missing-semicolon diagnostic, got: {:?}",
            outcome.diagnostics
        );
    };
    assert_eq!(
        diagnostic.explain_id.as_deref(),
        Some("syntax.return_semicolon")
    );
    let suggestion = diagnostic
        .suggestion
        .as_deref()
        .expect("expected a compiler-supplied edit");
    assert_eq!(suggestion.applicability, Applicability::MachineApplicable);
    assert_eq!(suggestion.file, "main.c");
    assert_eq!(suggestion.byte_start, source.find('}').unwrap());
    assert_eq!(suggestion.byte_end, suggestion.byte_start);
    assert_eq!(suggestion.replacement, ";");
}

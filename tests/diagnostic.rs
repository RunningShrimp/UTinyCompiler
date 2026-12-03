use std::fs;

use utiny_compiler::{Applicability, Manifest, ProjectInput, Session};

#[test]
fn diagnostic_explain_returns_a_stable_rule_for_known_id() {
    let rule = Session::new()
        .explain("type.argument", Some("go0/0.1"))
        .expect("known explain rule");

    assert_eq!(rule.explain_id, "type.argument");
    assert_eq!(rule.rule, "argument types must match the parameter type");
    assert!(rule.applicable_profiles.iter().any(|p| p == "go0/0.1"));
    let rendered = rule.render_human();
    assert!(rendered.contains("type.argument") || rendered.contains("E-GO0-TYPE"));
}

#[test]
fn diagnostic_explain_reports_unknown_ids_without_fabricating_a_rule() {
    assert!(Session::new().explain("missing.rule", None).is_none());
}

#[test]
fn missing_c0_return_semicolon_suggestion_binds_to_captured_source() {
    let root = std::env::temp_dir().join(format!(
        "utiny-diagnostic-suggestion-{}",
        std::process::id()
    ));
    fs::create_dir_all(&root).unwrap();
    let source = "int main(void) { return 6 }";
    fs::write(root.join("main.c0"), source).unwrap();
    let outcome = Session::new().check(&ProjectInput::from_manifest(
        root.clone(),
        Manifest {
            language_profile: "c0-safe/0.1".to_owned(),
            target: "utiny-vm32-v1".to_owned(),
            files: vec!["main.c0".to_owned()],
        },
    ));
    fs::remove_dir_all(root).unwrap();

    assert!(!outcome.ok);
    let [diagnostic] = outcome.diagnostics.as_slice() else {
        panic!("expected one missing-semicolon diagnostic");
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
    assert_eq!(suggestion.file, "main.c0");
    assert_eq!(suggestion.byte_start, source.find('}').unwrap());
    assert_eq!(suggestion.byte_end, suggestion.byte_start);
    assert_eq!(suggestion.replacement, ";");
}

use utiny_compiler::{DiagnosticExplainQuery, Request, Session, Status};

#[test]
fn diagnostic_explain_returns_a_stable_rule_for_known_id() {
    let response = Session::new().execute(Request::DiagnosticExplain(DiagnosticExplainQuery {
        id: "type.argument".to_owned(),
        language_profile: Some("go0/0.1".to_owned()),
    }));

    assert_eq!(response.status, Status::Ok);
    assert_eq!(response.operation, "diagnostic.explain");
    assert_eq!(response.result["explain_id"], "type.argument");
    assert_eq!(
        response.result["rule"],
        "argument types must match the parameter type"
    );
    assert_eq!(response.result["applicable_profiles"][0], "go0/0.1");
    assert!(response.diagnostics.is_empty());
}

#[test]
fn diagnostic_explain_reports_unknown_ids_without_fabricating_a_rule() {
    let response = Session::new().execute(Request::DiagnosticExplain(DiagnosticExplainQuery {
        id: "missing.rule".to_owned(),
        language_profile: None,
    }));

    assert_eq!(response.status, Status::Failed);
    assert_eq!(response.operation, "diagnostic.explain");
    assert_eq!(response.diagnostics[0].code, "E-DIAGNOSTIC-UNKNOWN");
    assert_eq!(response.diagnostics[0].category, "project_config");
    assert_eq!(
        response.result["available_operations"][0],
        "diagnostic.explain"
    );
}

#[test]
fn missing_c0_return_semicolon_suggestion_binds_to_captured_source() {
    use std::fs;
    use utiny_compiler::{Manifest, ProjectInput, source::digest_bytes};

    let root = std::env::temp_dir().join(format!(
        "utiny-diagnostic-suggestion-{}",
        std::process::id()
    ));
    fs::create_dir_all(&root).unwrap();
    let source = "int main(void) { return 6 }";
    let path = root.join("main.c0");
    fs::write(path, source).unwrap();
    let response = Session::new().execute(Request::Check(ProjectInput::from_manifest(
        root.clone(),
        Manifest {
            language_profile: "c0-safe/0.1".to_owned(),
            target: "utiny-vm32-v1".to_owned(),
            files: vec!["main.c0".to_owned()],
        },
    )));
    fs::remove_dir_all(root).unwrap();

    assert_eq!(response.status, Status::Failed);
    let [diagnostic] = response.diagnostics.as_slice() else {
        panic!("expected one missing-semicolon diagnostic");
    };
    assert_eq!(
        diagnostic.explain_id.as_deref(),
        Some("syntax.return_semicolon")
    );
    let [suggestion] = diagnostic.suggestions.as_slice() else {
        panic!("expected a compiler-supplied edit");
    };
    assert_eq!(suggestion["snapshot_id"], response.snapshot_id.unwrap());
    assert_eq!(suggestion["applicability"], "machine_applicable");
    let edit = &suggestion["edits"][0];
    assert_eq!(edit["file"], "main.c0");
    assert_eq!(edit["start"], source.find('}').unwrap());
    assert_eq!(edit["end"], edit["start"]);
    assert_eq!(edit["original_digest"], digest_bytes(b""));
    assert_eq!(edit["replacement"], ";");
}

use std::process::{Command, ExitStatus};

use serde_json::Value;

fn invoke(args: &[&str]) -> (ExitStatus, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_utiny"))
        .args(["--format", "json"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    let response = serde_json::from_slice(&output.stdout).expect("one JSON response");
    (output.status, response)
}

#[test]
fn test_protocol_capabilities_declares_implemented_operations() {
    let (status, response) = invoke(&["capabilities", "--operation", "verify"]);
    assert_eq!(status.code(), Some(0));
    assert_eq!(response["schema_version"], "utiny.response.v1");
    assert_eq!(response["operation"], "capabilities");
    assert_eq!(response["status"], "ok");
    assert_eq!(response["result"]["supported"], true);
}

#[test]
fn test_protocol_invalid_requests_keep_the_json_envelope() {
    let (status, response) = invoke(&["check", "--unknown", "value"]);
    assert_eq!(status.code(), Some(2));
    assert_eq!(response["operation"], "check");
    assert_eq!(response["status"], "error");
    assert_eq!(response["diagnostics"][0]["code"], "E-CLI-USAGE");

    let (status, response) = invoke(&["check", "--manifest", "does-not-exist.json"]);
    assert_eq!(status.code(), Some(2));
    assert_eq!(response["operation"], "check");
    assert!(response["snapshot_id"].is_null());
    assert_eq!(response["diagnostics"][0]["code"], "E-MANIFEST-READ");
}

#[test]
fn test_protocol_unknown_diagnostic_has_an_explicit_result() {
    let (status, response) = invoke(&["diagnostic", "explain", "unknown.rule"]);
    assert_eq!(status.code(), Some(1));
    assert_eq!(response["operation"], "diagnostic.explain");
    assert_eq!(response["diagnostics"][0]["code"], "E-DIAGNOSTIC-UNKNOWN");
}

#[test]
fn test_protocol_validates_query_selector_combinations() {
    for options in [
        vec!["--at", "main.c0:no-byte"],
        vec!["--symbol-id", "symbol-id"],
        vec!["--snapshot", "sha256:snapshot"],
        vec![
            "--at",
            "main.c0:0",
            "--symbol-id",
            "symbol-id",
            "--snapshot",
            "sha256:snapshot",
        ],
    ] {
        let mut args = vec!["query", "calls", "--manifest", "project.json"];
        args.extend(options);
        let (status, response) = invoke(&args);
        assert_eq!(status.code(), Some(2));
        assert_eq!(response["operation"], "query");
        assert_eq!(response["diagnostics"][0]["code"], "E-CLI-USAGE");
    }
}

#[test]
fn test_protocol_missing_baseline_preserves_current_snapshot() {
    let manifest = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/harness/c0/project.json"
    );
    let missing = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/harness/c0/missing.json"
    );
    let (_, inspect) = invoke(&["project", "inspect", "--manifest", manifest]);
    let (status, response) = invoke(&[
        "impact",
        "--manifest",
        manifest,
        "--baseline-manifest",
        missing,
    ]);
    assert_eq!(status.code(), Some(1));
    assert_eq!(response["operation"], "impact");
    assert_eq!(response["status"], "partial");
    assert_eq!(response["snapshot_id"], inspect["snapshot_id"]);
    assert!(response["snapshot_id"].as_str().is_some());
    assert_eq!(
        response["result"]["unknown"][0]["reason"],
        "baseline_unavailable"
    );
    assert_eq!(response["diagnostics"][0]["code"], "E-MANIFEST-READ");
}

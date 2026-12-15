//! TEST-SCHEMA-01 … TEST-SCHEMA-04: the pure-Rust replacement for the
//! `node` checks inside `scripts/self-check.sh` (OPT-07, tasks.md T20).
//!
//! The schema assertions used to run through a `node - <<'NODE'` heredoc,
//! which made the self-check depend on a Node.js install. They now live in
//! this integration test, together with the structural file checks that the
//! script performs on the CI workflow, the script itself and the live
//! `docs/project/INSTANCE.md` index. Every test reads files directly; no subprocess
//! is spawned and no file is written.

use std::fs;

/// The pure-compiler diagnostic JSON schema (SPEC-CHECK-001, AC-CHK-06).
const SCHEMA_PATH: &str = "docs/design/api-contracts/diagnostic-json.schema.json";

/// Properties the schema must require and define.
const REQUIRED: [&str; 6] = ["code", "level", "stage", "message", "spans", "rendered"];

/// Agent/Harness/Loop envelope fields the schema must never contain (C3).
const FORBIDDEN: [&str; 9] = [
    "request_id",
    "coverage",
    "action_plan",
    "loop_delta",
    "stop_signal",
    "next_actions",
    "preconditions",
    "overlay_result",
    "hypothetical_snapshot_id",
];

/// The longest `docs/project/INSTANCE.md` may get while staying a live index.
const INSTANCE_LINE_CAP: usize = 80;

fn read(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_else(|error| panic!("read {path}: {error}"))
}

/// TEST-SCHEMA-01, the schema keeps the pure-compiler shape: required keys
/// present, no Agent envelope field, unknown properties forbidden.
#[test]
fn test_schema_01_diagnostic_json_keeps_pure_compiler_shape() {
    let schema: serde_json::Value =
        serde_json::from_str(&read(SCHEMA_PATH)).expect("parse diagnostic-json schema");
    let required = schema
        .get("required")
        .and_then(|value| value.as_array())
        .expect("schema declares a required array");
    let properties = schema
        .get("properties")
        .and_then(|value| value.as_object())
        .expect("schema declares a properties object");
    let mut violations = Vec::new();
    for key in REQUIRED {
        if !required.iter().any(|item| item == key) || !properties.contains_key(key) {
            violations.push(format!("missing required property: {key}"));
        }
    }
    for key in FORBIDDEN {
        if properties.contains_key(key) {
            violations.push(format!("Agent/Harness field present: {key}"));
        }
    }
    if schema.get("additionalProperties") != Some(&serde_json::Value::Bool(false)) {
        violations.push("additionalProperties is not false".to_owned());
    }
    assert!(
        violations.is_empty(),
        "TEST-SCHEMA-01: {SCHEMA_PATH} drifted from the pure-compiler shape:\n  {}",
        violations.join("\n  ")
    );
}

/// TEST-SCHEMA-02, the self-check needs no Node.js: the script must not
/// mention `node` at all once its schema checks moved into this file.
#[test]
fn test_schema_02_self_check_stays_pure_rust() {
    let script = read("scripts/self-check.sh");
    assert!(
        !script.contains("node"),
        "TEST-SCHEMA-02: scripts/self-check.sh still depends on node; \
         move the remaining checks into tests/schema_self_check.rs"
    );
}

/// TEST-SCHEMA-03, CI runs every layout/schema gate: the workflow must name
/// the layout tests, this file and the self-check script.
#[test]
fn test_schema_03_ci_runs_the_layout_and_schema_gates() {
    let ci = read(".github/workflows/ci.yml");
    let mut violations = Vec::new();
    for gate in [
        "--test crate_file_layout",
        "--test frontend_crate_layout",
        "--test schema_self_check",
        "bash scripts/self-check.sh",
    ] {
        if !ci.contains(gate) {
            violations.push(format!("ci.yml does not run: {gate}"));
        }
    }
    assert!(
        violations.is_empty(),
        "TEST-SCHEMA-03: missing CI targets:\n  {}",
        violations.join("\n  ")
    );
}

/// TEST-SCHEMA-04, `docs/project/INSTANCE.md` stays a live index: it was slimmed to
/// a status page in commit `aace9c4`; the cap keeps it from regrowing into
/// the archived ledger (`docs/archive/instance-ledger-2026-12.md`).
#[test]
fn test_schema_04_instance_stays_a_live_index() {
    let lines = read("docs/project/INSTANCE.md").lines().count();
    assert!(
        lines <= INSTANCE_LINE_CAP,
        "TEST-SCHEMA-04: docs/project/INSTANCE.md is {lines} lines, cap \
         {INSTANCE_LINE_CAP}; archive history into docs/archive/ instead"
    );
}

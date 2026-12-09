use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-pure-m1-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(full, contents).expect("write");
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_utiny"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .expect("invoke utiny")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn test_m1_removed_agent_harness_loop_subcommands_and_flags_rejected() {
    let p = TempProject::new("reject-agent");
    p.write("main.c", "int main(void) { return 0; }\n");
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["main.c"]}"#,
    );

    let forbidden: &[&[&str]] = &[
        &["capabilities"],
        &["project", "inspect", "--manifest", "project.json"],
        // OPT-06 Wave 2 T22 (2026-12-10) revived `utiny query` as a pure
        // compiler semantic query (symbols|refs|calls|impact over the IR
        // index, QUERY_KEYS-whitelisted output). The agent-harness query
        // channel stays forbidden: any non-semantic kind is a usage error.
        &["query", "plan", "--manifest", "project.json"],
        &["impact", "--manifest", "project.json"],
        &["verify", "--manifest", "project.json", "--plan", "p.json"],
        &["suggest-verify", "--manifest", "project.json"],
        &["--format", "jsonl", "check", "--manifest", "project.json"],
        &["--format", "json", "check", "--manifest", "project.json"],
        &[
            "--max-response-bytes",
            "4096",
            "check",
            "--manifest",
            "project.json",
        ],
        &["check", "--manifest", "project.json", "--overlay", "{}"],
        &[
            "check",
            "--manifest",
            "project.json",
            "--prev-snapshot",
            "sha256:0",
        ],
        &["check", "--manifest", "project.json", "--history", "[]"],
    ];

    for args in forbidden {
        let out = p.run(args);
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected usage error exit 2 for removed command/flag {args:?}, got code={:?} stdout={} stderr={}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn test_m1_pure_rustc_cli_error_formats_explain_graph_and_zero_envelope_keys() {
    let p = TempProject::new("pure-cli");
    p.write(
        "main.go",
        "package main\nfunc main() {\n    var a int32 = 1\n    var b float32 = a\n    _ = b\n}\n",
    );
    p.write(
        "project.json",
        r#"{"language_profile":"go1/0.3","target":"utiny-vm64-v2","files":["main.go"],"stdlib":true}"#,
    );

    // 1. --error-format human (default): pure rustc header, NO [category=... stage=...] noise
    let human = p.run(&[
        "check",
        "--manifest",
        "project.json",
        "--error-format",
        "human",
    ]);
    assert_eq!(human.status.code(), Some(1));
    let h_err = String::from_utf8(human.stderr).unwrap();
    assert!(
        h_err.starts_with("error[E-TYPE-ASSIGN]:"),
        "human stderr:\n{h_err}"
    );
    assert!(h_err.contains("--> main.go:4:"), "human stderr:\n{h_err}");
    assert!(
        !h_err.contains("[category="),
        "must not emit legacy metadata noise:\n{h_err}"
    );
    assert!(
        !h_err.contains("fingerprint="),
        "must not emit fingerprint noise in human mode:\n{h_err}"
    );
    assert!(
        h_err.contains("utiny --explain E-TYPE-ASSIGN"),
        "human stderr should point to --explain:\n{h_err}"
    );

    // 2. --error-format short: single-line file:line:col: error[CODE]: msg
    let short = p.run(&[
        "check",
        "--manifest",
        "project.json",
        "--error-format",
        "short",
    ]);
    assert_eq!(short.status.code(), Some(1));
    let s_err = String::from_utf8(short.stderr).unwrap();
    assert!(
        s_err
            .lines()
            .any(|l| l.starts_with("main.go:4:") && l.contains("error[E-TYPE-ASSIGN]:")),
        "short stderr:\n{s_err}"
    );

    // 3. --error-format json: pure NDJSON diagnostic objects strictly matching diagnostic-json.schema.json
    let json_out = p.run(&[
        "check",
        "--manifest",
        "project.json",
        "--error-format",
        "json",
    ]);
    assert_eq!(json_out.status.code(), Some(1));
    let j_text = String::from_utf8(json_out.stderr).unwrap();
    let lines: Vec<&str> = j_text.lines().filter(|l| !l.trim().is_empty()).collect();
    assert!(
        !lines.is_empty(),
        "expected NDJSON diagnostic lines on stderr"
    );
    let forbidden_keys = [
        "request_id",
        "coverage",
        "action_plan",
        "loop_delta",
        "stop_signal",
        "next_actions",
        "preconditions",
        "overlay_result",
        "hypothetical_snapshot_id",
        "schema_version",
    ];
    for line in &lines {
        let obj: Value = serde_json::from_str(line).expect("valid JSON line");
        let map = obj.as_object().expect("JSON object");
        for fk in forbidden_keys {
            assert!(
                !map.contains_key(fk),
                "forbidden Agent/envelope key {fk} in {line}"
            );
        }
        for req in ["code", "level", "stage", "message", "spans", "rendered"] {
            assert!(
                map.contains_key(req),
                "missing required key {req} in {line}"
            );
        }
        let spans = map["spans"].as_array().expect("spans array");
        assert!(!spans.is_empty());
        assert_eq!(spans[0]["is_primary"], true);
        assert!(spans[0]["line_start"].as_u64().unwrap() >= 1);
    }

    // 4. utiny --explain E-TYPE-ASSIGN
    let exp = p.run(&["--explain", "E-TYPE-ASSIGN"]);
    assert_eq!(exp.status.code(), Some(0));
    let exp_out = String::from_utf8(exp.stdout).unwrap();
    assert!(exp_out.contains("E-TYPE-ASSIGN"), "{exp_out}");
    assert!(!exp_out.contains("next_actions"), "{exp_out}");

    // 5. utiny graph --manifest ... --format text|json|dot
    p.write("main.go", "package main\nfunc main() {}\n");
    for fmt in ["text", "json", "dot"] {
        let g = p.run(&["graph", "--manifest", "project.json", "--format", fmt]);
        assert_eq!(
            g.status.code(),
            Some(0),
            "graph --format {fmt} failed: {}",
            String::from_utf8_lossy(&g.stderr)
        );
    }

    // 6. --max-errors & --deny-warnings accepted cleanly
    let ok = p.run(&[
        "check",
        "--manifest",
        "project.json",
        "--max-errors",
        "8",
        "--deny-warnings",
    ]);
    assert_eq!(
        ok.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
}

#[test]
fn test_m1_json_diagnostics_normalize_nonstring_fields_and_match_schema() {
    let p = TempProject::new("json-canonical");
    p.write(
        "main.go0",
        "package main\nfunc add(a int, b int) int { return a + b }\nfunc main() {\n    add(1)\n}\n",
    );
    p.write(
        "project.json",
        r#"{"language_profile":"go0/0.1","target":"utiny-vm32-v1","files":["main.go0"]}"#,
    );

    let json = p.run(&[
        "check",
        "--manifest",
        "project.json",
        "--error-format",
        "json",
    ]);
    assert_eq!(
        json.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&json.stderr)
    );
    let stderr = String::from_utf8(json.stderr).unwrap();

    let schema_raw = fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/detailed-design/api-contracts/diagnostic-json.schema.json"
    ))
    .expect("read diagnostic-json.schema.json");
    let schema: Value = serde_json::from_str(&schema_raw).expect("parse schema");
    let allowed: Vec<&str> = schema["properties"]
        .as_object()
        .expect("schema properties")
        .keys()
        .map(String::as_str)
        .collect();
    let required: Vec<&str> = schema["required"]
        .as_array()
        .expect("schema required")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let level_enum: Vec<&str> = schema["properties"]["level"]["enum"]
        .as_array()
        .expect("level enum")
        .iter()
        .filter_map(Value::as_str)
        .collect();

    let mut saw_arity = false;
    for line in stderr.lines().filter(|l| !l.trim().is_empty()) {
        let diag: Value = serde_json::from_str(line)
            .unwrap_or_else(|e| panic!("non-JSON diagnostic line {line:?}: {e}"));
        let obj = diag.as_object().expect("diagnostic object");
        for key in obj.keys() {
            assert!(
                allowed.contains(&key.as_str()),
                "field {key:?} is not in the schema whitelist"
            );
        }
        for req in &required {
            assert!(obj.contains_key(*req), "missing required field {req}");
        }
        let level = diag["level"].as_str().expect("string level");
        assert!(
            level_enum.contains(&level),
            "level {level:?} not in schema enum {level_enum:?}"
        );
        assert!(diag["stage"].is_string(), "stage must stay a string");
        if diag["code"] == "E-GO0-CALL-ARITY" {
            saw_arity = true;
            assert_eq!(
                diag["expected"],
                Value::String("2".into()),
                "non-string expected must normalize to a canonical string"
            );
            assert_eq!(
                diag["actual"],
                Value::String("1".into()),
                "non-string actual must normalize to a canonical string"
            );
        }
    }
    assert!(
        saw_arity,
        "expected E-GO0-CALL-ARITY in json diagnostics: {stderr}"
    );
}

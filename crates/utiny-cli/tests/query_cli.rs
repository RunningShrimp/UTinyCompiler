//! TEST-QUERY-CLI (OPT-09 · Wave 3 · T22): read-only semantic `utiny query`
//! over the compiled IR programs. Red-green contract tests for the four query
//! kinds (symbols | refs | calls | impact), deterministic JSON output with
//! `--limit` hard truncation, cold/warm byte identity, `--jobs` equivalence,
//! five-language coverage and zero orchestration envelope keys.
//!
//! Red state: `query` is not a dispatch target yet, so every happy-path test
//! fails with the plain usage error; only the rejection tests can pass.

use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-query-cli-{tag}-{}-{}",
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
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .expect("invoke utiny")
    }

    fn run_json(&self, args: &[&str]) -> (i32, Value, String) {
        let out = self.run(args);
        let code = out.status.code().unwrap_or(-1);
        let stdout = String::from_utf8(out.stdout).expect("utf8 stdout");
        let stderr = String::from_utf8(out.stderr).expect("utf8 stderr");
        assert!(
            code == 0,
            "query must succeed: args={args:?} exit={code} stderr={stderr}"
        );
        let line = stdout
            .lines()
            .last()
            .unwrap_or_else(|| panic!("empty query stdout: {stdout:?}"));
        let value: Value = serde_json::from_str(line).expect("query stdout is one JSON line");
        (code, value, stderr)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// C source whose call graph is main -> third -> helper (plus helper itself).
const C_THREE_FN: &str = "int helper(int a) { return a + 1; }\n\
     int third(int a) { return helper(a) + 1; }\n\
     int main(void) { return third(2); }\n";

fn c_project(tag: &str, profile: &str, source: &str) -> TempProject {
    let p = TempProject::new(tag);
    p.write("main.c", source);
    p.write(
        "project.json",
        &format!(
            r#"{{"language_profile":"{profile}","target":"utiny-vm64-v2","files":["main.c"]}}"#
        ),
    );
    p
}

const QUERY_KEYS: [&str; 8] = [
    "query",
    "profile",
    "target",
    "snapshot",
    "total",
    "truncated_total",
    "items",
    "name",
];

fn assert_no_envelope(value: &Value) {
    let obj = value.as_object().expect("query output is a JSON object");
    for key in obj.keys() {
        assert!(
            QUERY_KEYS.contains(&key.as_str()),
            "query output carries an unexpected envelope key: {key}"
        );
    }
}

#[test]
fn test_query_symbols_lists_functions_deterministically() {
    let p = c_project("symbols", "c11/0.3", C_THREE_FN);
    let (_, first, _) = p.run_json(&["query", "symbols", "--manifest", "project.json"]);
    let (_, second, _) = p.run_json(&["query", "symbols", "--manifest", "project.json"]);
    assert_no_envelope(&first);
    assert_eq!(
        first, second,
        "cold and warm query runs must be byte-stable"
    );
    assert_eq!(first["query"], "symbols");
    assert_eq!(first["profile"], "c11/0.3");
    assert_eq!(first["total"], 3);
    let names: Vec<&str> = first["items"]
        .as_array()
        .expect("items array")
        .iter()
        .map(|item| item["name"].as_str().expect("symbol name"))
        .collect();
    assert_eq!(
        names,
        vec!["helper", "main", "third"],
        "sorted symbol names"
    );
}

#[test]
fn test_query_calls_reports_direct_edges() {
    let p = c_project("calls", "c11/0.3", C_THREE_FN);
    let (_, value, _) = p.run_json(&["query", "calls", "--manifest", "project.json"]);
    assert_no_envelope(&value);
    let edges: Vec<(String, String)> = value["items"]
        .as_array()
        .expect("items array")
        .iter()
        .map(|item| {
            (
                item["caller"].as_str().expect("caller").to_owned(),
                item["callee"].as_str().expect("callee").to_owned(),
            )
        })
        .collect();
    assert!(edges.contains(&("main".to_owned(), "third".to_owned())));
    assert!(edges.contains(&("third".to_owned(), "helper".to_owned())));
}

#[test]
fn test_query_refs_groups_callers_by_target() {
    let p = c_project("refs", "c11/0.3", C_THREE_FN);
    let (_, value, _) = p.run_json(&[
        "query",
        "refs",
        "--name",
        "helper",
        "--manifest",
        "project.json",
    ]);
    assert_no_envelope(&value);
    assert_eq!(value["query"], "refs");
    assert_eq!(value["name"], "helper");
    let callers: Vec<&str> = value["items"]
        .as_array()
        .expect("items array")
        .iter()
        .map(|item| item["caller"].as_str().expect("caller"))
        .collect();
    assert_eq!(callers, vec!["third"], "helper is only called by third");
}

#[test]
fn test_query_impact_is_reverse_call_closure() {
    let p = c_project("impact", "c11/0.3", C_THREE_FN);
    let (_, value, _) = p.run_json(&[
        "query",
        "impact",
        "--name",
        "helper",
        "--manifest",
        "project.json",
    ]);
    assert_no_envelope(&value);
    assert_eq!(value["query"], "impact");
    let impacted: Vec<&str> = value["items"]
        .as_array()
        .expect("items array")
        .iter()
        .map(|item| item.as_str().expect("impacted symbol name"))
        .collect();
    assert_eq!(
        impacted,
        vec!["main", "third"],
        "helper impacts its transitive callers, sorted"
    );

    let (_, entry, _) = p.run_json(&[
        "query",
        "impact",
        "--name",
        "main",
        "--manifest",
        "project.json",
    ]);
    let impacted: Vec<&str> = entry["items"]
        .as_array()
        .expect("items array")
        .iter()
        .map(|item| item.as_str().expect("impacted symbol name"))
        .collect();
    assert!(impacted.is_empty(), "the entry symbol has no callers");
}

#[test]
fn test_query_limit_hard_truncates() {
    let p = c_project("limit", "c11/0.3", C_THREE_FN);
    let (_, value, _) = p.run_json(&[
        "query",
        "symbols",
        "--limit",
        "2",
        "--manifest",
        "project.json",
    ]);
    assert_no_envelope(&value);
    let items = value["items"].as_array().expect("items array");
    assert_eq!(items.len(), 2, "--limit hard-truncates the item list");
    assert_eq!(value["total"], 3);
    assert_eq!(value["truncated_total"], 3, "total before truncation");
}

#[test]
fn test_query_covers_five_language_profiles() {
    // c0-safe/0.1 (IR v1); the safe C profile pairs with utiny-vm32-v1
    let c0 = TempProject::new("cov-c0");
    c0.write("main.c", C_THREE_FN);
    c0.write(
        "project.json",
        r#"{"language_profile":"c0-safe/0.1","target":"utiny-vm32-v1","files":["main.c"]}"#,
    );
    let (_, value, _) = c0.run_json(&["query", "symbols", "--manifest", "project.json"]);
    assert_eq!(value["total"], 3, "c0-safe v1 program indexes 3 functions");

    // go1/0.3 (IR v2)
    let go = TempProject::new("cov-go");
    go.write(
        "src/main.go",
        "package main\n\nfunc helper(a int) int {\n\treturn a + 1\n}\n\nfunc main() {\n\t_ = helper(1)\n}\n",
    );
    go.write(
        "project.json",
        r#"{"language_profile":"go1/0.3","target":"utiny-vm64-v2","files":["src/main.go"]}"#,
    );
    let (_, value, _) = go.run_json(&["query", "symbols", "--manifest", "project.json"]);
    assert_eq!(value["total"], 2, "go1 program indexes helper and main");

    // py3/0.1 (IR v2)
    let py = TempProject::new("cov-py");
    py.write(
        "main.py",
        "def helper(a):\n    return a + 1\n\ndef main():\n    return helper(1)\n",
    );
    py.write(
        "project.json",
        r#"{"language_profile":"py3/0.1","target":"utiny-vm64-v2","files":["main.py"]}"#,
    );
    let (_, value, _) = py.run_json(&["query", "symbols", "--manifest", "project.json"]);
    assert_eq!(value["total"], 2, "py3 program indexes helper and main");

    // rust2024/0.1 (IR v2)
    let rust = TempProject::new("cov-rust");
    rust.write(
        "src/main.rs",
        "fn helper(a: i32) -> i32 {\n    a + 1\n}\n\nfn main() {\n    let _ = helper(1);\n}\n",
    );
    rust.write(
        "project.json",
        r#"{"language_profile":"rust2024/0.1","target":"utiny-vm64-v2","files":["src/main.rs"]}"#,
    );
    let (_, value, _) = rust.run_json(&["query", "symbols", "--manifest", "project.json"]);
    assert_eq!(
        value["total"], 2,
        "rust2024 program indexes helper and main"
    );

    // minilang/0.1 (IR v2)
    let mlang = TempProject::new("cov-mlang");
    mlang.write(
        "main.mlang",
        "module main;\npub fn helper(a: i32) -> i32 {\n    return a + 1;\n}\npub fn main() -> i32 {\n    return helper(1);\n}\n",
    );
    mlang.write(
        "project.json",
        r#"{"language_profile":"minilang/0.1","target":"utiny-vm64-v2","files":["main.mlang"]}"#,
    );
    let (_, value, _) = mlang.run_json(&["query", "symbols", "--manifest", "project.json"]);
    assert_eq!(
        value["total"], 2,
        "minilang program indexes helper and main"
    );
}

#[test]
fn test_query_jobs_equivalence() {
    let p = c_project("jobs", "c11/0.3", C_THREE_FN);
    let (_, one, _) = p.run_json(&[
        "query",
        "calls",
        "--jobs",
        "1",
        "--manifest",
        "project.json",
    ]);
    let (_, two, _) = p.run_json(&[
        "query",
        "calls",
        "--jobs",
        "2",
        "--manifest",
        "project.json",
    ]);
    assert_eq!(one, two, "query output must be parallel-independent");
}

#[test]
fn test_query_rejects_bad_kind_and_missing_name() {
    let p = c_project("reject", "c11/0.3", C_THREE_FN);
    let out = p.run(&["query", "bogus", "--manifest", "project.json"]);
    assert_eq!(
        out.status.code(),
        Some(2),
        "unknown query kind is a usage error"
    );
    let stderr = String::from_utf8(out.stderr).expect("utf8 stderr");
    assert!(
        stderr.contains("--error-format accepts"),
        "plain usage text"
    );

    let out = p.run(&["query", "refs", "--manifest", "project.json"]);
    assert_eq!(out.status.code(), Some(2), "refs requires --name");

    // Under --error-format json the usage error must be a JSON usage line (T18).
    let out = p.run(&[
        "--error-format",
        "json",
        "query",
        "bogus",
        "--manifest",
        "project.json",
    ]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8(out.stderr).expect("utf8 stderr");
    let line = stderr.lines().last().expect("one JSON usage line");
    let value: Value = serde_json::from_str(line).expect("json usage line parses");
    assert_eq!(value["code"], "E-CLI-USAGE");
}

/// I-fix: `query` must honor the project-source flags its USAGE promises
/// (`--root`, `--compile-commands`) and the `--error-format` report format.
#[test]
fn query_symbols_honors_root_flag() {
    let p = c_project("q-root", "c11/0.3", C_THREE_FN);
    // Run from the parent dir so only --root can locate the project.
    let parent = p.0.parent().unwrap().to_path_buf();
    let out = Command::new(env!("CARGO_BIN_EXE_utiny"))
        .current_dir(&parent)
        .args(["query", "symbols", "--root"])
        .arg(&p.0)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("invoke utiny");
    assert!(
        out.status.success(),
        "--root query failed: {:?} stderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).expect("utf8 stdout");
    assert!(stdout.contains("\"helper\""), "{stdout}");
}

#[test]
fn query_symbols_honors_compile_commands_flag() {
    let p = TempProject::new("q-ccdb");
    p.write("main.c", C_THREE_FN);
    let croot = p.0.canonicalize().unwrap().to_string_lossy().into_owned();
    p.write(
        "compile_commands.json",
        &format!(
            r#"[{{"directory":"{croot}","file":"main.c","arguments":["clang","-c","main.c"]}}]"#
        ),
    );
    let (_, value, _) = p.run_json(&[
        "query",
        "symbols",
        "--compile-commands",
        "compile_commands.json",
    ]);
    assert_no_envelope(&value);
}

#[test]
fn query_rejects_conflicting_project_sources() {
    let p = c_project("q-conflict", "c11/0.3", C_THREE_FN);
    let out = p.run(&[
        "query",
        "symbols",
        "--manifest",
        "project.json",
        "--root",
        ".",
    ]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8(out.stderr).expect("utf8 stderr");
    assert!(
        stderr.contains("provide exactly one of --manifest, --root, or --compile-commands"),
        "{stderr}"
    );
}

#[test]
fn query_report_failures_honor_error_format() {
    let p = c_project("q-fmt", "c11/0.3", C_THREE_FN);
    let out = p.run(&[
        "query",
        "symbols",
        "--manifest",
        "missing.json",
        "--error-format",
        "json",
    ]);
    assert_ne!(out.status.code(), Some(0));
    let stderr = String::from_utf8(out.stderr).expect("utf8 stderr");
    let line = stderr.lines().next().expect("one report line");
    let value: Value =
        serde_json::from_str(line).expect("stderr must be JSON with --error-format json");
    assert!(value.get("code").is_some(), "{stderr}");
}

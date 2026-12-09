use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use serde_json::Value;
use utiny_compiler::driver::cache::CacheMode;
use utiny_compiler::{ProjectInput, Session};

const FORBIDDEN_AGENT_KEYS: &[&str] = &[
    "request_id",
    "coverage",
    "action_plan",
    "loop_delta",
    "stop_signal",
    "next_actions",
    "overlay_result",
    "preconditions",
    "hypothetical_snapshot_id",
];

fn utiny_bin() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let current = std::env::current_exe().expect("locate current test executable");
        let target_profile_dir = current
            .parent()
            .and_then(|p| {
                if p.file_name().is_some_and(|n| n == "deps") {
                    p.parent()
                } else {
                    Some(p)
                }
            })
            .expect("locate target profile directory");
        let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
        let candidate = target_profile_dir.join(bin_name);
        if candidate.is_file() {
            return candidate;
        }
        let status = Command::new("cargo")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["build", "--locked", "--bin", "utiny"])
            .status()
            .expect("invoke cargo build --locked --bin utiny");
        assert!(status.success(), "cargo build --locked --bin utiny failed");
        if candidate.is_file() {
            return candidate;
        }
        let fallback = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("debug")
            .join(bin_name);
        assert!(
            fallback.is_file(),
            "built utiny binary not found at {}",
            fallback.display()
        );
        fallback
    })
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-fb-parity-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp project dir");
        Self(path)
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    fn write(&self, rel: &str, contents: &str) {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(full, contents).expect("write project file");
    }

    fn run_cli(&self, args: &[&str]) -> Output {
        Command::new(utiny_bin())
            .current_dir(&self.0)
            .args(args)
            .output()
            .expect("spawn utiny binary")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Parses pure NDJSON diagnostic output (`--error-format json`) emitted on stderr (or stdout).
fn parse_ndjson_diagnostics(output: &Output) -> Vec<Value> {
    let raw = if !output.stderr.is_empty() {
        String::from_utf8(output.stderr.clone()).expect("UTF-8 stderr")
    } else {
        String::from_utf8(output.stdout.clone()).expect("UTF-8 stdout")
    };
    let mut items = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let val: Value = serde_json::from_str(trimmed)
            .unwrap_or_else(|e| panic!("NDJSON line invalid ({e}):\n{trimmed}"));
        let obj = val.as_object().expect("diagnostic JSON object");
        for forbidden in FORBIDDEN_AGENT_KEYS {
            assert!(
                !obj.contains_key(*forbidden),
                "forbidden Agent/Harness key `{forbidden}` found in pure diagnostic JSON: {val}"
            );
        }
        items.push(val);
    }
    items
}

/// `N-DIAG-TRUNCATED` is a schema-shaped meta note line, not a diagnostic;
/// count root diagnostics by filtering it out.
fn count_root_diagnostics(diags: &[Value]) -> usize {
    diags
        .iter()
        .filter(|d| d["code"] != "N-DIAG-TRUNCATED")
        .count()
}

fn assert_valid_span(span: &Value) {
    let line_start = span["line_start"].as_u64().expect("line_start u64");
    let col_start = span["column_start"].as_u64().expect("column_start u64");
    let line_end = span["line_end"].as_u64().expect("line_end u64");
    let col_end = span["column_end"].as_u64().expect("column_end u64");
    assert!(line_start >= 1, "line_start >= 1: {span}");
    assert!(col_start >= 1, "column_start >= 1: {span}");
    assert!(line_end >= line_start, "line_end >= line_start: {span}");
    assert!(col_end >= 1, "column_end >= 1: {span}");
}

fn primary_span(diag: &Value) -> &Value {
    diag["spans"]
        .as_array()
        .expect("spans array")
        .iter()
        .find(|s| s["is_primary"] == true)
        .unwrap_or_else(|| panic!("missing primary span in {diag}"))
}

fn go1_example1_source() -> &'static str {
    concat!(
        "package main\n",              // line 1
        "func take(count int32) {}\n", // line 2
        "func main() {\n",             // line 3
        "    var a int32 = 1\n",       // line 4
        "    var x float32 = a\n",     // line 5: error 1 (E-TYPE-ASSIGN)
        "    y := x + 1.0\n",          // line 6: poisoned cascade suppressed
        "    _ = y\n",                 // line 7
        "    var b int32 = 2\n",       // line 8
        "    var c int32 = b\n",       // line 9
        "    _ = c\n",                 // line 10
        "    // independent error\n",  // line 11
        "    take(true)\n",            // line 12: error 2 (E-TYPE-ARGUMENT)
        "}\n",                         // line 13
    )
}

// Pure rustc-style JSON, short, and human rendering on multi-error Go1 source
#[test]
fn test_go1_example1_end_to_end_json_short_and_rustc_ascii_render() {
    let p = TempProject::new("go1-example1");
    let src = go1_example1_source();
    p.write("main.go", src);
    p.write(
        "project.json",
        r#"{"language_profile":"go1/0.3","target":"utiny-vm64-v2","files":["main.go"]}"#,
    );

    // 1. CLI `check --error-format json` (pure NDJSON, zero Agent envelope)
    let json_out = p.run_cli(&[
        "check",
        "--manifest",
        "project.json",
        "--error-format",
        "json",
    ]);
    assert_eq!(json_out.status.code(), Some(1));
    let diags = parse_ndjson_diagnostics(&json_out);
    assert_eq!(
        count_root_diagnostics(&diags),
        2,
        "expected exactly 2 root diagnostics (cascade suppressed), got: {diags:#?}"
    );

    let roots: Vec<&serde_json::Value> = diags
        .iter()
        .filter(|d| d["code"] != "N-DIAG-TRUNCATED")
        .collect();
    for d in &roots {
        assert_eq!(d["level"], "error");
        assert!(d["stage"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(d["message"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(d["rendered"].as_str().is_some_and(|s| !s.is_empty()));
        assert_valid_span(primary_span(d));
    }

    // Diagnostic 1: E-TYPE-ASSIGN on line 5
    let d1 = &diags[0];
    assert_eq!(d1["code"], "E-TYPE-ASSIGN");
    assert_eq!(primary_span(d1)["line_start"], 5);
    assert_eq!(d1["expected"], "float32");
    assert_eq!(d1["actual"], "int32");
    let sug = &d1["suggestion"];
    assert_eq!(sug["file"], "main.go");
    assert_eq!(sug["replacement"], "float32(a)");
    let start = sug["byte_start"].as_u64().unwrap() as usize;
    let end = sug["byte_end"].as_u64().unwrap() as usize;
    assert_eq!(&src.as_bytes()[start..end], b"a");

    // Diagnostic 2: E-TYPE-ARGUMENT on line 12
    let d2 = &diags[1];
    assert_eq!(d2["code"], "E-TYPE-ARGUMENT");
    assert_eq!(primary_span(d2)["line_start"], 12);
    assert_eq!(d2["expected"], "int32");
    assert_eq!(d2["actual"], "bool");

    // 2. CLI `check --error-format short`
    let short_out = p.run_cli(&[
        "check",
        "--manifest",
        "project.json",
        "--error-format",
        "short",
    ]);
    assert_eq!(short_out.status.code(), Some(1));
    let short_err = String::from_utf8(short_out.stderr).expect("UTF-8 short stderr");
    let short_lines: Vec<&str> = short_err.lines().collect();
    assert_eq!(short_lines.len(), 2, "short output:\n{short_err}");
    assert!(short_lines[0].starts_with("main.go:5:"));
    assert!(short_lines[0].contains("error[E-TYPE-ASSIGN]:"));
    assert!(short_lines[1].starts_with("main.go:12:"));
    assert!(short_lines[1].contains("error[E-TYPE-ARGUMENT]:"));

    // 3. Pure rustc human stderr verification
    let human_out = p.run_cli(&["check", "--manifest", "project.json"]);
    assert_eq!(human_out.status.code(), Some(1));
    assert!(
        human_out.stdout.is_empty(),
        "human check failure must keep stdout empty, got: {}",
        String::from_utf8_lossy(&human_out.stdout)
    );
    assert!(
        human_out.stderr.iter().all(|&b| b < 128),
        "human stderr must be pure ASCII"
    );
    let stderr = String::from_utf8(human_out.stderr).expect("ASCII is valid UTF-8");
    assert!(!stderr.contains('\x1b'));
    assert!(
        stderr.starts_with("error[E-TYPE-ASSIGN]:"),
        "pure rustc header must start with error[CODE]:\n{stderr}"
    );
    assert!(!stderr.contains("fingerprint="));
    assert!(!stderr.contains("category="));
    assert!(stderr.contains("--> main.go:5:"));
    assert!(stderr.contains("var x float32 = a"));
    assert!(stderr.contains("take(true)"));
    assert!(stderr.contains("^^^"));
    assert!(stderr.contains("---"));
    assert!(stderr.contains("= help: convert explicitly with float32(a)"));
    assert!(stderr.contains("error: aborting due to 2 previous errors"));
    assert!(stderr.contains("utiny --explain E-TYPE-ASSIGN"));

    // 4. Session library API parity
    let input = ProjectInput::from_manifest_file(p.path("project.json")).expect("load manifest");
    let lib_res = Session::new().check(&input);
    assert!(!lib_res.ok);
    assert_eq!(lib_res.suppressed_cascade_count, 1);
    assert_eq!(lib_res.diagnostics.len(), 2);
}

// C11 (c11/0.3) macro expansion backtrace + multi-error recovery + poisoned cascade suppression
#[test]
fn test_c11_macro_expansion_backtrace_and_multi_error_recovery() {
    let p = TempProject::new("c11-macro-bt");
    p.write(
        "inc/macros.h",
        concat!(
            "#pragma once\n",
            "struct Box { int v; };\n",
            "#define BAD_PTR(box_var) (box_var)\n",
        ),
    );
    p.write(
        "main.c",
        concat!(
            "#include \"macros.h\"\n",
            "int main(void) {\n",
            "    struct Box b = { 1 };\n",
            "    int *p = BAD_PTR(b);\n",
            "    int y = *p + 1;\n",
            "    int z = undeclared_ident;\n",
            "    return 0;\n",
            "}\n",
        ),
    );
    p.write(
        "project.json",
        r#"{
            "language_profile": "c11/0.3",
            "target": "utiny-vm64-v2",
            "include_dirs": ["inc"],
            "modules": [{"id": "main.c", "files": ["main.c"]}]
        }"#,
    );

    let json_out = p.run_cli(&[
        "check",
        "--manifest",
        "project.json",
        "--error-format",
        "json",
    ]);
    assert_eq!(json_out.status.code(), Some(1));
    let diags = parse_ndjson_diagnostics(&json_out);
    assert_eq!(
        count_root_diagnostics(&diags),
        2,
        "expected 2 root C11 diagnostics (macro type error + undeclared ident), got: {diags:#?}"
    );

    let macro_diag = diags
        .iter()
        .find(|d| d["code"] == "E-TYPE-ASSIGN")
        .expect("E-TYPE-ASSIGN diagnostic from macro expansion");
    assert_valid_span(primary_span(macro_diag));
    let spans = macro_diag["spans"].as_array().expect("spans");
    let macro_span = spans
        .iter()
        .find(|s| s["file"] == "inc/macros.h" && s["is_primary"] == false)
        .unwrap_or_else(|| {
            panic!("expected macro definition span in inc/macros.h: {macro_diag:#?}")
        });
    assert_eq!(macro_span["line_start"], 3);

    assert!(diags.iter().any(|d| d["code"] == "E-C11-DECLARATION"));

    // Session API confirms 1 suppressed cascade
    let input = ProjectInput::from_manifest_file(p.path("project.json")).expect("manifest");
    let lib_res = Session::new().check(&input);
    assert!(!lib_res.ok);
    assert_eq!(lib_res.diagnostics.len(), 2);
    assert_eq!(lib_res.suppressed_cascade_count, 1);

    // Pure rustc human rendering includes macro provenance pointing to inc/macros.h:3
    let human_out = p.run_cli(&["check", "--manifest", "project.json"]);
    assert_eq!(human_out.status.code(), Some(1));
    assert!(human_out.stderr.iter().all(|&b| b < 128));
    let stderr = String::from_utf8(human_out.stderr).expect("ASCII stderr");
    assert!(!stderr.contains('\x1b'));
    assert!(
        stderr.contains("inc/macros.h:3:"),
        "expected macro expansion location in human stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("BAD_PTR"),
        "expected macro name in human stderr:\n{stderr}"
    );
    assert!(stderr.contains("error[E-C11-DECLARATION]"));
}

// Cross-edit fingerprint stability (+10 lines) in Go1 and C11
#[test]
fn test_cross_edit_fingerprint_stability_go1_and_c11() {
    let ten_lines = concat!(
        "// inserted line 1\n",
        "// inserted line 2\n",
        "\n",
        "// inserted line 4\n",
        "// inserted line 5\n",
        "// inserted line 6\n",
        "\n",
        "// inserted line 8\n",
        "// inserted line 9\n",
        "// inserted line 10\n",
    );

    // 1. Go1 (`go1/0.3`)
    {
        let p = TempProject::new("fp-go1");
        let before = concat!(
            "package main\n",
            "func take(count int32) {}\n",
            "func main() {\n",
            "    var a int32 = 1\n",
            "    var x float32 = a\n",
            "    y := x + 1.0\n",
            "    _ = y\n",
            "    take(true)\n",
            "}\n",
        );
        let after = format!(
            "package main\nfunc take(count int32) {{}}\n{ten_lines}func main() {{\n    var a int32 = 1\n    var x float32 = a\n    y := x + 1.0\n    _ = y\n    take(true)\n}}\n"
        );
        p.write(
            "project.json",
            r#"{"language_profile":"go1/0.3","target":"utiny-vm64-v2","files":["main.go"]}"#,
        );
        p.write("main.go", before);
        let r_before = Session::new()
            .check(&ProjectInput::from_manifest_file(p.path("project.json")).expect("manifest"));
        p.write("main.go", &after);
        let r_after = Session::new()
            .check(&ProjectInput::from_manifest_file(p.path("project.json")).expect("manifest"));

        assert_eq!(r_before.diagnostics.len(), 2);
        assert_eq!(r_after.diagnostics.len(), 2);
        for (b, a) in r_before.diagnostics.iter().zip(r_after.diagnostics.iter()) {
            assert_eq!(
                a.location.as_ref().unwrap().line,
                b.location.as_ref().unwrap().line + 10
            );
            assert!(a.primary.as_ref().unwrap().start > b.primary.as_ref().unwrap().start);
            assert_eq!(a.fingerprint, b.fingerprint);
        }
    }

    // 2. C11 (`c11/0.3`)
    {
        let p = TempProject::new("fp-c11");
        let before = concat!(
            "struct Box { int v; };\n",
            "int main(void) {\n",
            "    struct Box b = { 1 };\n",
            "    int *p = b;\n",
            "    int y = *p + 1;\n",
            "    int z = undeclared_ident;\n",
            "    return z;\n",
            "}\n",
        );
        let after = format!(
            "struct Box {{ int v; }};\n{ten_lines}int main(void) {{\n    struct Box b = {{ 1 }};\n    int *p = b;\n    int y = *p + 1;\n    int z = undeclared_ident;\n    return z;\n}}\n"
        );
        p.write(
            "project.json",
            r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["main.c"]}"#,
        );
        p.write("main.c", before);
        let r_before = Session::new()
            .check(&ProjectInput::from_manifest_file(p.path("project.json")).expect("manifest"));
        p.write("main.c", &after);
        let r_after = Session::new()
            .check(&ProjectInput::from_manifest_file(p.path("project.json")).expect("manifest"));

        assert_eq!(r_before.diagnostics.len(), 2);
        assert_eq!(r_after.diagnostics.len(), 2);
        for (b, a) in r_before.diagnostics.iter().zip(r_after.diagnostics.iter()) {
            assert_eq!(a.fingerprint, b.fingerprint);
            assert!(a.primary.as_ref().unwrap().start > b.primary.as_ref().unwrap().start);
            assert_eq!(
                a.location.as_ref().unwrap().line,
                b.location.as_ref().unwrap().line + 10
            );
        }
    }
}

// Parallel --jobs 1/2/4/8 byte-for-byte diagnostic parity across json, short, and human formats
#[test]
fn test_parallel_jobs_1_2_4_8_byte_for_byte_json_and_human_parity() {
    let p = TempProject::new("par-jobs-parity");
    p.write(
        "inc/common.h",
        concat!(
            "#pragma once\n",
            "struct Pair { int a; int b; };\n",
            "#define BAD_CAST_BOX(x) (x)\n",
            "#define MISSING_EXPR(v) ((v) + missing_macro_sym)\n",
        ),
    );
    p.write(
        "src/m1.c",
        concat!(
            "#include \"common.h\"\n",
            "int fn1(void) {\n",
            "    struct Pair pr = { 1, 2 };\n",
            "    int *p = BAD_CAST_BOX(pr);\n",
            "    return *p;\n",
            "}\n",
        ),
    );
    p.write(
        "src/m2.c",
        concat!(
            "#include \"common.h\"\n",
            "int fn2(void) {\n",
            "    return MISSING_EXPR(10);\n",
            "}\n",
        ),
    );
    p.write(
        "src/m3.c",
        concat!(
            "#include \"common.h\"\n",
            "int fn3(void) {\n",
            "    int a = unknown_sym_m3;\n",
            "    return a;\n",
            "}\n",
        ),
    );
    p.write(
        "src/m4.c",
        concat!(
            "#include \"common.h\"\n",
            "int main(void) {\n",
            "    const int k = 5;\n",
            "    k = 6;\n",
            "    return k;\n",
            "}\n",
        ),
    );
    p.write(
        "project.json",
        r#"{
            "language_profile": "c11/0.3",
            "target": "utiny-vm64-v2",
            "include_dirs": ["inc"],
            "files": ["src/m1.c", "src/m2.c", "src/m3.c", "src/m4.c"]
        }"#,
    );

    let mut json_outputs: BTreeMap<usize, Vec<u8>> = BTreeMap::new();
    let mut human_outputs: BTreeMap<usize, Vec<u8>> = BTreeMap::new();
    let mut short_outputs: BTreeMap<usize, Vec<u8>> = BTreeMap::new();

    for jobs in [1usize, 2, 4, 8] {
        let jobs_str = jobs.to_string();
        let cache_dir = p.path(&format!("cache_j{jobs}"));
        let cache_str = cache_dir.to_str().unwrap();

        let j_out = p.run_cli(&[
            "check",
            "--cache-dir",
            cache_str,
            "--error-format",
            "json",
            "--jobs",
            &jobs_str,
            "--manifest",
            "project.json",
            "--full",
        ]);
        assert_eq!(j_out.status.code(), Some(1));
        let parsed = parse_ndjson_diagnostics(&j_out);
        assert!(
            parsed.len() >= 4,
            "expected diagnostics from all 4 C11 modules, got: {parsed:#?}"
        );
        json_outputs.insert(jobs, j_out.stderr);

        let h_out = p.run_cli(&[
            "check",
            "--cache-dir",
            cache_str,
            "--jobs",
            &jobs_str,
            "--manifest",
            "project.json",
            "--full",
        ]);
        assert_eq!(h_out.status.code(), Some(1));
        assert!(h_out.stdout.is_empty());
        assert!(h_out.stderr.iter().all(|&b| b < 128));
        human_outputs.insert(jobs, h_out.stderr);

        let s_out = p.run_cli(&[
            "check",
            "--cache-dir",
            cache_str,
            "--error-format",
            "short",
            "--jobs",
            &jobs_str,
            "--manifest",
            "project.json",
            "--full",
        ]);
        assert_eq!(s_out.status.code(), Some(1));
        short_outputs.insert(jobs, s_out.stderr);
    }

    for jobs in [2usize, 4, 8] {
        assert_eq!(human_outputs[&jobs], human_outputs[&1]);
        assert_eq!(json_outputs[&jobs], json_outputs[&1]);
        assert_eq!(short_outputs[&jobs], short_outputs[&1]);
    }
}

// Cross-process incremental vs --full multi-error parity across a multi-file edit sequence
#[test]
fn test_cross_process_incremental_vs_full_multi_error_parity() {
    let p = TempProject::new("inc-vs-full-parity");
    let cache_dir = p.path(".utiny-cache");
    let cache_str = cache_dir.to_str().unwrap().to_owned();

    p.write(
        "inc/api.h",
        "#pragma once\nstruct Item { int v; };\nint good_fn(int x);\n",
    );
    p.write(
        "src/good.c",
        "#include \"api.h\"\nint good_fn(int x) { return x + 1; }\n",
    );
    p.write(
        "src/bad_a.c",
        "#include \"api.h\"\nint bad_a(void) { struct Item it = {1}; int *p = it; int y = *p + 1; return missing_a; }\n",
    );
    p.write(
        "src/bad_b.c",
        "#include \"api.h\"\nint main(void) { return missing_b + good_fn(1); }\n",
    );
    p.write(
        "project.json",
        r#"{
            "language_profile": "c11/0.3",
            "target": "utiny-vm64-v2",
            "include_dirs": ["inc"],
            "files": ["src/good.c", "src/bad_a.c", "src/bad_b.c"]
        }"#,
    );

    let assert_parity = |step: &str| {
        for fmt in ["human", "short", "json"] {
            let inc_out = p.run_cli(&[
                "check",
                "--cache-dir",
                &cache_str,
                "--error-format",
                fmt,
                "--manifest",
                "project.json",
            ]);
            let full_out = p.run_cli(&[
                "check",
                "--cache-dir",
                &cache_str,
                "--error-format",
                fmt,
                "--manifest",
                "project.json",
                "--full",
            ]);
            assert_eq!(
                inc_out.status.code(),
                full_out.status.code(),
                "step {step} fmt {fmt}"
            );
            assert_eq!(inc_out.stdout, full_out.stdout, "step {step} fmt {fmt}");
            assert_eq!(inc_out.stderr, full_out.stderr, "step {step} fmt {fmt}");
            if fmt == "json" {
                let diags = parse_ndjson_diagnostics(&inc_out);
                assert!(
                    diags.len() >= 2,
                    "step {step} should emit >= 2 errors: {diags:#?}"
                );
            }
        }
    };

    assert_parity("step1_initial");
    assert_parity("step1_warm");

    p.write(
        "src/good.c",
        "#include \"api.h\"\nint good_fn(int x) { return x + broken_good_sym; }\n",
    );
    p.write(
        "src/bad_b.c",
        "#include \"api.h\"\nint main(void) { return good_fn(2); }\n",
    );
    assert_parity("step2_after_cross_file_edit");

    p.write(
        "inc/api.h",
        "#pragma once\n#define BONUS 9\nstruct Item { int v; int w; };\nint good_fn(int x);\n",
    );
    assert_parity("step3_after_header_edit");
}

// Pathological & adversarial inputs resilience + bounded --max-errors truncation
#[test]
fn test_adversarial_and_pathological_inputs_resilience_and_truncation() {
    let deep_parens_200 = format!("{}1{}", "(".repeat(200), ")".repeat(200));
    let deep_braces_200 = format!("{}{}", "{".repeat(200), "}".repeat(200));
    let garbage = "@#$%^&*;;}}((".repeat(40);

    let c11_deep_parens = format!("int main(void) {{ return {deep_parens_200}; }}\n");
    let c11_deep_braces = format!("int main(void) {{ {deep_braces_200} return 0; }}\n");
    let go1_deep_parens = format!("package main\nfunc main() {{ _ = {deep_parens_200} }}\n");
    let go1_deep_braces = format!("package main\nfunc main() {{ {deep_braces_200} }}\n");

    let cases: Vec<(&str, &str, &str, &str)> = vec![
        ("c11_deep_parens_200", "c11/0.3", "main.c", &c11_deep_parens),
        (
            "go1_deep_parens_200",
            "go1/0.3",
            "main.go",
            &go1_deep_parens,
        ),
        ("c11_deep_braces_200", "c11/0.3", "main.c", &c11_deep_braces),
        (
            "go1_deep_braces_200",
            "go1/0.3",
            "main.go",
            &go1_deep_braces,
        ),
        (
            "c11_trunc_string",
            "c11/0.3",
            "main.c",
            "int main(void) { char *s = \"unterminated string",
        ),
        (
            "go1_trunc_string",
            "go1/0.3",
            "main.go",
            "package main\nfunc main() { s := \"unterminated string",
        ),
        (
            "c11_trunc_comment",
            "c11/0.3",
            "main.c",
            "int main(void) { /* unterminated block comment",
        ),
        (
            "go1_trunc_comment",
            "go1/0.3",
            "main.go",
            "package main\nfunc main() { /* unterminated block comment",
        ),
        ("c11_garbage_punct", "c11/0.3", "main.c", &garbage),
        ("go1_garbage_punct", "go1/0.3", "main.go", &garbage),
        (
            "c11_trunc_mid_token",
            "c11/0.3",
            "main.c",
            "int main(void) { int x = 0x",
        ),
        (
            "go1_trunc_mid_token",
            "go1/0.3",
            "main.go",
            "package main\nfunc main() { x := 0x",
        ),
    ];

    assert!(cases.len() >= 10);

    for (name, profile, file, src) in cases {
        let p = TempProject::new(name);
        p.write(file, src);
        p.write(
            "project.json",
            &format!(
                r#"{{"language_profile":"{profile}","target":"utiny-vm64-v2","files":["{file}"]}}"#
            ),
        );

        let input = ProjectInput::from_manifest_file(p.path("project.json")).expect("manifest");
        let start = Instant::now();
        let r1 = Session::new().check(&input);
        let elapsed1 = start.elapsed();
        assert!(
            elapsed1.as_secs_f64() < 2.0,
            "adversarial case {name} took {:.3}s (>= 2s)",
            elapsed1.as_secs_f64()
        );

        let r2 = Session::new().check(&input);
        assert_eq!(r1.ok, r2.ok);
        assert_eq!(
            serde_json::to_value(&r1.diagnostics).unwrap(),
            serde_json::to_value(&r2.diagnostics).unwrap(),
        );
        if !name.contains("deep_parens") && !name.contains("deep_braces") {
            assert!(!r1.ok, "case {name} should fail");
            assert!(!r1.diagnostics.is_empty());
        }
    }

    // 100 consecutive type errors in Go1 (`go1/0.3`) -> deterministic truncation at --max-errors 16
    {
        let p = TempProject::new("go1-100-errors");
        let mut src = String::from("package main\nfunc main() {\n    var base int32 = 1\n");
        for i in 0..100 {
            src.push_str(&format!("    var v{i} float32 = base\n"));
        }
        src.push_str("}\n");
        p.write("main.go", &src);
        p.write(
            "project.json",
            r#"{"language_profile":"go1/0.3","target":"utiny-vm64-v2","files":["main.go"]}"#,
        );

        let t0 = Instant::now();
        let out1 = p.run_cli(&[
            "check",
            "--error-format",
            "json",
            "--max-errors",
            "16",
            "--manifest",
            "project.json",
        ]);
        assert!(t0.elapsed().as_secs_f64() < 2.0);
        assert_eq!(out1.status.code(), Some(1));
        let j1 = parse_ndjson_diagnostics(&out1);

        let out2 = p.run_cli(&[
            "check",
            "--error-format",
            "json",
            "--max-errors",
            "16",
            "--manifest",
            "project.json",
        ]);
        let j2 = parse_ndjson_diagnostics(&out2);
        assert_eq!(j1, j2);
        assert_eq!(count_root_diagnostics(&j1), 16);

        let input = ProjectInput::from_manifest_file(p.path("project.json")).expect("manifest");
        let resp = Session::new().with_max_diagnostics(16).check(&input);
        assert_eq!(resp.diagnostics.len(), 16);
        let trunc = resp.truncation.expect("truncation metadata");
        assert!(trunc.truncated);
        assert_eq!(trunc.returned_count, 16);
        assert!(trunc.total_count >= 50);
    }

    // 100 consecutive type errors in C11 (`c11/0.3`) -> deterministic truncation at --max-errors 16
    {
        let p = TempProject::new("c11-100-errors");
        let mut src =
            String::from("struct Box { int v; };\nint main(void) {\n    struct Box b = { 1 };\n");
        for i in 0..100 {
            src.push_str(&format!("    int *p{i} = b;\n"));
        }
        src.push_str("    return 0;\n}\n");
        p.write("main.c", &src);
        p.write(
            "project.json",
            r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["main.c"]}"#,
        );

        let t0 = Instant::now();
        let out1 = p.run_cli(&[
            "check",
            "--error-format",
            "json",
            "--max-errors",
            "16",
            "--manifest",
            "project.json",
        ]);
        assert!(t0.elapsed().as_secs_f64() < 2.0);
        assert_eq!(out1.status.code(), Some(1));
        let j1 = parse_ndjson_diagnostics(&out1);

        let out2 = p.run_cli(&[
            "check",
            "--error-format",
            "json",
            "--max-errors",
            "16",
            "--manifest",
            "project.json",
        ]);
        let j2 = parse_ndjson_diagnostics(&out2);
        assert_eq!(j1, j2);
        assert_eq!(count_root_diagnostics(&j1), 16);
    }
}

// CLI `utiny --explain CODE` across pure compiler error codes and unknown ID rejection
#[test]
fn test_cli_explain_pure_compiler_codes_and_unknown() {
    let p = TempProject::new("explain-cli");
    let known_ids = [
        "E-SPI-DUPLICATE-PROFILE",
        "E-DEP-CYCLE",
        "E-LINK-SIGNATURE-MISMATCH",
        "E-VM-DEADLOCK",
        "E-TYPE-ASSIGN",
        "syntax.return_semicolon",
    ];

    for id in known_ids {
        let out = p.run_cli(&["--explain", id]);
        assert_eq!(
            out.status.code(),
            Some(0),
            "--explain {id} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8(out.stdout).expect("UTF-8 explain output");
        assert!(
            text.contains("Rule:"),
            "missing Rule section for {id}:\n{text}"
        );
        if id.starts_with("E-") {
            assert!(text.contains(id), "missing id {id} in explain:\n{text}");
        }
        assert!(text.len() > 20, "explain output too short for {id}");
    }

    let unknown_out = p.run_cli(&["--explain", "E-DOES-NOT-EXIST-999"]);
    assert_eq!(unknown_out.status.code(), Some(1));
    let stderr = String::from_utf8(unknown_out.stderr).expect("UTF-8 stderr");
    assert!(stderr.contains("E-DIAGNOSTIC-UNKNOWN"));

    p.write("main.c", "int main(void) { return 0; }\n");
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["main.c"]}"#,
    );
    let inp = ProjectInput::from_manifest_file(p.path("project.json")).expect("manifest");
    let ok = Session::new().with_cache_mode(CacheMode::Full).check(&inp);
    assert!(ok.ok);
    let _ = Path::new("project.json");
}

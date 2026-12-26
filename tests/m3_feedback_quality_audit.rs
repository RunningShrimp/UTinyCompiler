//! M3 Feedback Quality, 100% `--explain` Coverage, Determinism & SPI Parity Audit (`SPEC-CHECK-001`).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use utiny_compiler::Session;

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

const FORBIDDEN_OBSOLETE_CODES: &[&str] = &[
    "E-CAPABILITY-UNKNOWN-OPERATION",
    "E-IMPACT-BASELINE",
    "E-OVERLAY-FORMAT",
    "E-OVERLAY-STALE",
    "E-OVERLAY-PATH",
    "E-OVERLAY-INVALID-RANGE",
    "E-OVERLAY-DIGEST-MISMATCH",
    "E-QUERY-REQUEST",
    "E-VERIFY-PLAN",
    "E-VERIFY-SNAPSHOT",
];

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-m3-audit-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp project dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&full, contents).expect("write fixture");
        full
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn utiny_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = option_env!("CARGO_BIN_EXE_utiny") {
            return PathBuf::from(p);
        }
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe
            .ancestors()
            .find(|dir| dir.file_name().is_some_and(|n| n == "deps"))
            .and_then(Path::parent)
            .or_else(|| {
                exe.ancestors()
                    .find(|dir| dir.file_name().is_some_and(|n| n == "build"))
                    .and_then(Path::parent)
            })
            .expect("target profile dir");
        let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
        let candidate = profile_dir.join(bin_name);
        let needs_build = match (fs::metadata(&candidate), fs::metadata(&exe)) {
            (Ok(bm), Ok(em)) => match (bm.modified().ok(), em.modified().ok()) {
                (Some(b), Some(e)) => b < e,
                _ => true,
            },
            _ => true,
        };
        if needs_build {
            let status = Command::new("cargo")
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .args(["build", "--locked", "-p", "utiny-cli", "--bin", "utiny"])
                .status()
                .expect("build utiny");
            assert!(status.success(), "cargo build --bin utiny failed");
        }
        candidate
    })
}

fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn utiny")
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if p.file_name().and_then(|s| s.to_str()) == Some("tests") {
                continue;
            }
            collect_rs_files(&p, out);
        } else if p.extension().and_then(|s| s.to_str()) == Some("rs") {
            out.push(p);
        }
    }
}

fn extract_diagnostic_codes(src: &str, out: &mut BTreeSet<String>) {
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let start = i + 1;
            let mut j = start;
            while j < bytes.len() && bytes[j] != b'"' {
                if bytes[j] == b'\\' && j + 1 < bytes.len() {
                    j += 2;
                    continue;
                }
                j += 1;
            }
            if j < bytes.len() {
                let candidate = &src[start..j];
                if is_diag_code(candidate) {
                    out.insert(candidate.to_owned());
                }
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
}

fn is_diag_code(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("E-").or_else(|| s.strip_prefix("W-")) else {
        return false;
    };
    if !rest.contains('-') {
        return false;
    }
    rest.split('-').all(|seg| {
        !seg.is_empty()
            && seg
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    })
}

fn parse_and_validate_pure_json(out: &Output) -> Vec<Value> {
    let stderr = String::from_utf8(out.stderr.clone()).expect("UTF-8 stderr");
    let mut diags = Vec::new();
    for line in stderr.lines().filter(|l| !l.trim().is_empty()) {
        let v: Value = serde_json::from_str(line)
            .unwrap_or_else(|e| panic!("invalid NDJSON line ({e}):\n{line}"));
        let obj = v.as_object().expect("diagnostic object");
        for key in FORBIDDEN_AGENT_KEYS {
            assert!(
                !obj.contains_key(*key),
                "forbidden Agent/Harness key `{key}` leaked into pure JSON: {v}"
            );
        }
        for req in ["code", "level", "stage", "message", "spans", "rendered"] {
            assert!(
                obj.contains_key(req),
                "required pure diagnostic JSON key `{req}` missing: {v}"
            );
        }
        assert!(matches!(v["level"].as_str(), Some("error" | "warning")));
        diags.push(v);
    }
    diags
}

// ============================================================================
// M3-01: Exhaustive 100% `--explain CODE` Coverage Audit Across ALL 5 Crates
// ============================================================================
#[test]
fn test_m3_01_100_percent_explain_coverage_across_all_workspace_crates() {
    let crates_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("crates");
    let mut rs_files = Vec::new();
    collect_rs_files(&crates_dir, &mut rs_files);
    assert!(!rs_files.is_empty(), "expected crate source files");

    let mut codes = BTreeSet::new();
    for file in &rs_files {
        let text = fs::read_to_string(file).expect("read crate source");
        extract_diagnostic_codes(&text, &mut codes);
    }
    assert!(
        codes.len() >= 200,
        "expected >= 200 compiler diagnostic codes, found {}",
        codes.len()
    );

    // Zero obsolete Agent/Harness/Overlay codes remain in crates/
    for obsolete in FORBIDDEN_OBSOLETE_CODES {
        assert!(
            !codes.contains(*obsolete),
            "obsolete Agent/Overlay diagnostic code `{obsolete}` still referenced in crates/"
        );
    }

    // 100% of ALL emitted codes resolve in Session::explain with summary + rule + >= 1 bad/good example
    let session = Session::new();
    let mut missing = Vec::new();
    let mut no_examples = Vec::new();
    for code in &codes {
        match session.explain(code, None) {
            None => missing.push(code.clone()),
            Some(rule) => {
                assert!(!rule.summary.trim().is_empty(), "empty summary for {code}");
                assert!(!rule.rule.trim().is_empty(), "empty rule for {code}");
                if rule.examples.is_empty()
                    || rule.examples[0].bad.trim().is_empty()
                    || rule.examples[0].good.trim().is_empty()
                {
                    no_examples.push(code.clone());
                }
            }
        }
    }
    assert!(
        missing.is_empty(),
        "missing --explain entries ({}/{}): {missing:?}",
        missing.len(),
        codes.len()
    );
    assert!(
        no_examples.is_empty(),
        "codes missing bad/good examples ({}/{}): {no_examples:?}",
        no_examples.len(),
        codes.len()
    );

    // Spot-check real CLI `utiny --explain CODE` across every language/subsystem
    let p = TempProject::new("explain-spot");
    for code in [
        "E-C0-SYNTAX",
        "E-GO0-TYPE",
        "E-TYPE-ASSIGN",
        "E-CHECK-MISSING-RETURN",
        "E-CHECK-ESCAPING-LOCAL",
        "E-CHECK-UNINIT-READ",
        "E-TYPE-INTERFACE-IMPL",
        "W-C11-IMPLICIT-NARROWING",
        "W-UNUSED-INCLUDE",
        "E-GO1-UNUSED-LOCAL",
        "E-GO1-UNUSED-IMPORT",
        "E-MINILANG-TYPE-ASSIGN",
        "E-LINK-SIGNATURE-MISMATCH",
        "E-VM-DIVIDE-BY-ZERO",
        "E-VM-ASM",
        "E-IR-ENTRY-SIGNATURE",
    ] {
        let out = run_cli(&p.0, &["--explain", code]);
        assert_eq!(out.status.code(), Some(0), "CLI --explain {code} failed");
        let text = String::from_utf8(out.stdout).expect("UTF-8");
        assert!(
            text.contains(code),
            "explain output missing {code}:\n{text}"
        );
        assert!(
            text.contains("Rule:"),
            "explain output missing Rule:\n{text}"
        );
        assert!(
            text.contains("Erroneous code:") && text.contains("Fixed code:"),
            "explain output missing bad/good examples for {code}:\n{text}"
        );
        if code == "E-IR-ENTRY-SIGNATURE" {
            // TEST-EXPLAIN-AUTHORITATIVE-EXAMPLES: the entry-signature rule must carry a
            // concrete go/rust example (protocol experiment 2026-12-10: both Doer groups hit
            // this rule as a second-order trap; the generic placeholder gave no guidance).
            assert!(
                !text.contains("// malformed IR"),
                "E-IR-ENTRY-SIGNATURE still renders the generic placeholder example:\n{text}"
            );
            assert!(
                text.contains("func main()") && text.contains("no return values"),
                "E-IR-ENTRY-SIGNATURE example must show the concrete main-signature rule:\n{text}"
            );
        }
        if code == "E-VM-ASM" {
            // TEST-EXPLAIN-AUTHORITATIVE-EXAMPLES: no operand/bounds/budget guard makes
            // inline assembly executable on the VM, so the generic `E-VM-*` placeholder
            // ("guard operands/bounds/budgets ...") names the wrong remedy.
            assert!(
                !text.contains("guard operands/bounds/budgets"),
                "E-VM-ASM still renders the generic VM placeholder example:\n{text}"
            );
            assert!(
                !text.contains("c11-emit"),
                "E-VM-ASM must not point at the removed c11-emit backend:\n{text}"
            );
            let fixed = text.split("Fixed code:").nth(1).unwrap_or("");
            assert!(
                fixed.contains("InlineAsm/CallBr"),
                "E-VM-ASM example must explain the portable-C workaround and Wave 2 InlineAsm/CallBr:\n{text}"
            );
        }
    }
}

// ============================================================================
// M3-02: Signal-to-Noise Audit for `short`, `human`, and `json` + Zero Host Path Leakage
// ============================================================================
#[test]
fn test_m3_02_three_format_signal_to_noise_and_zero_host_path_leakage() {
    let p = TempProject::new("snr-audit");
    p.write(
        "src/main.go",
        r#"package main

type Speaker interface {
    Speak() string
    Name() string
}

type Dog struct {
    Age int
}

func (d Dog) Speak() int {
    return d.Age
}

func sign(x int) int {
    if x > 0 {
        return 1
    }
}

func main() {
    var a int32 = 1
    var b float32 = a
    _ = b
    count := 42
    _ = count
    _ = cont
    var s Speaker = Dog{Age: 2}
    _ = s
    if true {
        _ = sign(1)
    }
}
"#,
    );
    p.write(
        "project.json",
        r#"{"language_profile":"go1/0.3","target":"utiny-vm64-v2","files":["src/main.go"]}"#,
    );

    let host_prefix = p.0.to_string_lossy().into_owned();

    // 1. Human format audit
    let h_out = run_cli(&p.0, &["check", "--manifest", "project.json"]);
    assert_eq!(h_out.status.code(), Some(1));
    assert!(h_out.stdout.is_empty());
    assert!(
        h_out.stderr.iter().all(|&b| b < 128),
        "human must be pure ASCII"
    );
    let human = String::from_utf8(h_out.stderr).expect("ASCII");
    assert!(!human.contains('\x1b'), "zero ANSI escapes");
    assert!(
        !human.contains(&host_prefix),
        "zero host absolute path leakage:\n{human}"
    );
    assert!(!human.contains("fingerprint="), "zero fingerprint noise");
    assert!(!human.contains("action_plan"), "zero Agent noise");
    assert!(human.contains("error[E-TYPE-ASSIGN]:"));
    assert!(human.contains("error[E-CHECK-MISSING-RETURN]:"));
    assert!(human.contains("error[E-TYPE-INTERFACE-IMPL]:"));
    assert!(human.contains("warning[W-CONST-CONDITION]:"));
    assert!(human.contains("--> src/main.go:"));
    assert!(human.contains("^^^"));
    assert!(human.contains("---"));
    assert!(human.contains("similar name exists: 'count'"));
    assert!(human.contains("For more information about an error, try `utiny --explain"));

    // 2. Short format audit
    let s_out = run_cli(
        &p.0,
        &[
            "check",
            "--manifest",
            "project.json",
            "--error-format",
            "short",
        ],
    );
    assert_eq!(s_out.status.code(), Some(1));
    let short = String::from_utf8(s_out.stderr).expect("UTF-8");
    assert!(!short.contains(&host_prefix));
    assert!(short.lines().count() >= 5, "short lines:\n{short}");
    for line in short.lines() {
        assert!(
            line.starts_with("src/main.go:")
                && (line.contains(": error[") || line.contains(": warning[")),
            "malformed short line: {line}"
        );
    }

    // 3. Pure NDJSON format audit
    let j_out = run_cli(
        &p.0,
        &[
            "check",
            "--manifest",
            "project.json",
            "--error-format",
            "json",
        ],
    );
    assert_eq!(j_out.status.code(), Some(1));
    let j_raw = String::from_utf8_lossy(&j_out.stderr);
    assert!(!j_raw.contains(&host_prefix));
    let j_diags = parse_and_validate_pure_json(&j_out);
    assert_eq!(j_diags.len(), short.lines().count());
}

// ============================================================================
// M3-03: MiniLang SPI Parity (`short`/`human`/`json`/`--explain`/`--deny-warnings`/jobs/cache)
// ============================================================================
#[test]
fn test_m3_03_minilang_spi_parity_across_formats_jobs_and_incremental_cache() {
    let p = TempProject::new("minilang-m3");
    p.write(
        "util/util.mlang",
        r#"module util;

pub fn scale(x: i32, unused_p: i32) -> i32 {
    let dead: i32 = 9;
    return x * 2;
}
"#,
    );
    p.write(
        "app/main.mlang",
        r#"module app;
import util;

pub fn main() -> i32 {
    if true {
        return util::scale(5, 0);
    }
    return 0;
}
"#,
    );
    p.write(
        "project.json",
        r#"{
  "language_profile": "minilang/0.1",
  "target": "utiny-vm64-v2",
  "modules": [
    {"id": "util", "dir": "util", "files": ["util/util.mlang"]},
    {"id": "app", "dir": "app", "files": ["app/main.mlang"]}
  ],
  "stdlib": false
}"#,
    );

    let cache = p.path(".cache");
    for deny in [false, true] {
        for fmt in ["short", "human", "json"] {
            let mut base: Option<(Option<i32>, Vec<u8>)> = None;
            for jobs in ["1", "2", "4", "8"] {
                let mut args = vec![
                    "check",
                    "--manifest",
                    "project.json",
                    "--full",
                    "--jobs",
                    jobs,
                    "--error-format",
                    fmt,
                ];
                if deny {
                    args.push("--deny-warnings");
                }
                let out = run_cli(&p.0, &args);
                assert_eq!(out.status.code(), Some(if deny { 1 } else { 0 }));
                assert!(!out.stderr.is_empty());
                if fmt == "json" {
                    let parsed = parse_and_validate_pure_json(&out);
                    assert!(parsed.len() >= 3);
                }
                if let Some((rc0, bytes0)) = &base {
                    assert_eq!(&out.status.code(), rc0);
                    assert_eq!(&out.stderr, bytes0, "minilang jobs={jobs} mismatch");
                } else {
                    base = Some((out.status.code(), out.stderr));
                }
            }
            let mut inc_args = vec![
                "check",
                "--cache-dir",
                cache.to_str().unwrap(),
                "--manifest",
                "project.json",
                "--jobs",
                "4",
                "--error-format",
                fmt,
            ];
            if deny {
                inc_args.push("--deny-warnings");
            }
            let _pop = run_cli(&p.0, &inc_args);
            let warm = run_cli(&p.0, &inc_args);
            let (rc0, bytes0) = base.unwrap();
            assert_eq!(warm.status.code(), rc0);
            assert_eq!(
                warm.stderr, bytes0,
                "minilang incremental mismatch deny={deny} fmt={fmt}"
            );
        }
    }
}

// ============================================================================
// M3-04: Runtime VM Fault `rustc`-Style Diagnostic Reporting Across All 3 Formats
// ============================================================================
#[test]
fn test_m3_04_runtime_vm_fault_rustc_snippet_rendering() {
    let p = TempProject::new("vm-fault-render");
    p.write(
        "main.c",
        r#"int denom(void) { return 0; }
int main(void) {
    int d = denom();
    return 42 / d;
}
"#,
    );
    p.write(
        "project.json",
        r#"{"language_profile":"c11/0.3","target":"utiny-vm64-v2","files":["main.c"]}"#,
    );
    let art = p.path("app.utir");
    let b = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--out",
            art.to_str().unwrap(),
        ],
    );
    assert_eq!(b.status.code(), Some(0));

    // Human runtime fault
    let rh = run_cli(&p.0, &["run", "--artifact", art.to_str().unwrap()]);
    assert_eq!(rh.status.code(), Some(1));
    let h_err = String::from_utf8(rh.stderr).expect("UTF-8");
    assert!(h_err.contains("error[E-VM-DIVIDE-BY-ZERO]:"), "{h_err}");
    assert!(h_err.contains("--> main.c:"), "{h_err}");

    // Short runtime fault
    let rs = run_cli(
        &p.0,
        &[
            "run",
            "--artifact",
            art.to_str().unwrap(),
            "--error-format",
            "short",
        ],
    );
    assert_eq!(rs.status.code(), Some(1));
    let s_err = String::from_utf8(rs.stderr).expect("UTF-8");
    assert!(s_err.contains("error[E-VM-DIVIDE-BY-ZERO]:"), "{s_err}");

    // Pure JSON runtime fault
    let rj = run_cli(
        &p.0,
        &[
            "run",
            "--artifact",
            art.to_str().unwrap(),
            "--error-format",
            "json",
        ],
    );
    assert_eq!(rj.status.code(), Some(1));
    let j_diags = parse_and_validate_pure_json(&rj);
    assert_eq!(j_diags.len(), 1);
    assert_eq!(j_diags[0]["code"], "E-VM-DIVIDE-BY-ZERO");
    assert_eq!(j_diags[0]["stage"], "runtime");
    assert_eq!(j_diags[0]["level"], "error");
}

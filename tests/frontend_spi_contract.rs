use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use serde_json::{Value, json};
use utiny_compiler::driver::cache::CacheMode;
use utiny_compiler::source::digest_bytes;
use utiny_compiler::utiny_frontends::registry::FrontendRegistry;
use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-spi-contract-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp project dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&full, contents).expect("write file");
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
            .parent()
            .and_then(Path::parent)
            .expect("target profile dir");
        let bin_name = if cfg!(windows) { "utiny.exe" } else { "utiny" };
        let candidate = profile_dir.join(bin_name);
        let needs_build = match (fs::metadata(&candidate), fs::metadata(&exe)) {
            (Ok(bin_meta), Ok(exe_meta)) => {
                match (bin_meta.modified().ok(), exe_meta.modified().ok()) {
                    (Some(bm), Some(em)) => bm < em,
                    _ => true,
                }
            }
            _ => true,
        };
        if needs_build {
            let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
            let mut cmd = Command::new(cargo);
            cmd.current_dir(env!("CARGO_MANIFEST_DIR"));
            cmd.args(["build", "--locked", "-p", "utiny-cli", "--bin", "utiny"]);
            if profile_dir.file_name().and_then(|s| s.to_str()) == Some("release") {
                cmd.arg("--release");
            }
            let status = cmd.status().expect("invoke cargo build for utiny binary");
            assert!(
                status.success(),
                "failed to build utiny CLI binary for contract tests"
            );
        }
        assert!(
            candidate.is_file(),
            "utiny binary missing at {}",
            candidate.display()
        );
        candidate
    })
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .args(args)
        .output()
        .expect("execute utiny CLI")
}

fn parse_ndjson_stderr(out: &Output) -> Vec<Value> {
    let stderr = String::from_utf8_lossy(&out.stderr);
    stderr
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            serde_json::from_str::<Value>(l)
                .unwrap_or_else(|e| panic!("invalid NDJSON line ({e}): {l}"))
        })
        .collect()
}

fn load_minilang_project(manifest: &Path) -> ProjectInput {
    let _ = Session::new();
    ProjectInput::from_manifest_file(manifest).expect("load minilang project manifest")
}

// ============================================================================
// 1. TEST-SPI-MINILANG-E2E-01
// ============================================================================
#[test]
fn test_spi_minilang_e2e_01_registry_build_run_and_visibility() {
    let session = Session::new();

    // 1. FrontendRegistry registers minilang/0.1 cleanly
    let registry = FrontendRegistry::builtin();
    let fe = registry.get("minilang/0.1").expect("minilang registered");
    assert_eq!(fe.descriptor().profile, "minilang/0.1");
    assert_eq!(fe.descriptor().target, "utiny-vm64-v2");
    assert_eq!(
        fe.descriptor().ir_version,
        utiny_core::project::IrVersion::V2
    );

    // 2. Multi-module minilang/0.1 workspace (structs, fields, loops, if/else, i64/f64 casts, cross-module calls)
    let proj = TempProject::new("e2e");
    proj.write(
        "util/util.mlang",
        r#"// util module with private helper and public exports
module util;

pub struct Vec2 {
    x: i32,
    y: i32,
}

fn bias() -> i32 {
    return 5;
}

pub fn double_with_bias(x: i32) -> i32 {
    return x * 2 + bias();
}

pub fn weighted_sum(n: i32) -> i32 {
    let i: i32 = 1;
    let acc: i64 = 0;
    while i <= n {
        if i % 2 == 0 {
            acc = acc + i64(i) * 3;
        } else {
            acc = acc + i64(i);
        }
        i = i + 1;
    }
    let half: f64 = f64(acc) / 2.0;
    return i32(half);
}

pub fn dot(a: Vec2, b: Vec2) -> i32 {
    return a.x * b.x + a.y * b.y;
}
"#,
    );
    proj.write(
        "app/main.mlang",
        r#"module app;
import util;

struct Pair {
    left: i32,
    right: i32,
}

fn combine(p: Pair) -> i32 {
    if p.left > 0 && p.right > 0 {
        return p.left + p.right;
    } else {
        return 0;
    }
}

pub fn main() -> i32 {
    let p: Pair = Pair { left: 3, right: 4 };
    let v1: util::Vec2 = util::Vec2 { x: 2, y: 5 };
    let v2: util::Vec2 = util::Vec2 { y: 6, x: 4 };
    let bonus = 0;
    let zero: i32 = 0;
    if !(false && (1 / zero == 0)) && (true || (1 / zero == 0)) {
        if -1 < 0 {
            bonus = 0;
        } else if 1 > 2 {
            bonus = 999;
        } else {
            bonus = 888;
        }
    }
    let base: i32 = combine(p);
    let d: i32 = util::double_with_bias(base);
    let w: i32 = util::weighted_sum(4);
    let dp: i32 = util::dot(v1, v2);
    return d + w + dp + bonus;
}
"#,
    );
    let manifest = proj.write(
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

    let input = load_minilang_project(&manifest);
    let ws = input.capture_workspace().expect("capture ws");
    assert_eq!(ws.modules.len(), 2);

    // 3. build -> .utir, DELETE ALL SOURCES, run --artifact on utiny-vm64-v2
    let artifact_dir = TempProject::new("e2e-artifact");
    let out_utir = artifact_dir.path("program.utir");
    let cli_build = run_cli(&[
        "build",
        "--manifest",
        manifest.to_str().unwrap(),
        "--out",
        out_utir.to_str().unwrap(),
    ]);
    assert_eq!(
        cli_build.status.code(),
        Some(0),
        "build failed: {}",
        String::from_utf8_lossy(&cli_build.stderr)
    );
    assert!(out_utir.is_file());

    // Delete all source files & manifest before running artifact!
    fs::remove_dir_all(&proj.0).expect("delete all sources");
    assert!(!manifest.exists());

    let cli_run_human = run_cli(&["run", "--artifact", out_utir.to_str().unwrap()]);
    assert_eq!(cli_run_human.status.code(), Some(0));
    let run_human_stdout = String::from_utf8_lossy(&cli_run_human.stdout);
    assert!(
        run_human_stdout.contains("language_result: 68"),
        "unexpected human run output:\n{run_human_stdout}"
    );

    // 4. Cross-module visibility: calling private `util::secret()` must emit E-MINILANG-UNEXPORTED
    let priv_proj = TempProject::new("e2e-priv");
    priv_proj.write(
        "util/util.mlang",
        "module util;\nfn secret() -> i32 { return 7; }\npub fn pub_ok() -> i32 { return secret(); }\n",
    );
    priv_proj.write(
        "app/main.mlang",
        "module app;\nimport util;\npub fn main() -> i32 { return util::secret(); }\n",
    );
    let priv_manifest = priv_proj.write(
        "project.json",
        r#"{
  "language_profile": "minilang/0.1",
  "target": "utiny-vm64-v2",
  "modules": [
    {"id": "util", "files": ["util/util.mlang"]},
    {"id": "app", "files": ["app/main.mlang"]}
  ],
  "stdlib": false
}"#,
    );
    let priv_res = session.check(&load_minilang_project(&priv_manifest));
    assert!(!priv_res.ok);
    assert!(
        priv_res
            .diagnostics
            .iter()
            .any(|d| d.code == "E-MINILANG-UNEXPORTED"),
        "expected E-MINILANG-UNEXPORTED, got: {:#?}",
        priv_res.diagnostics
    );
}

// ============================================================================
// 2. TEST-SPI-MINILANG-DIAG-01
// ============================================================================
#[test]
fn test_spi_minilang_diag_01_recovery_poison_rustc_fingerprint_explain_and_suggestions() {
    let session = Session::new();
    let proj = TempProject::new("diag");
    let src_v1 = r#"module main;

fn take(v: i32) -> i32 {
    return v;
}

pub fn main() -> i32 {
    let a: i32 = 1;
    let x: f64 = a;
    let y: f64 = x + 1.0;
    let z: i32 = take(true);
    return z;
}
"#;
    proj.write("main.mlang", src_v1);
    let manifest = proj.write(
        "project.json",
        r#"{
  "language_profile": "minilang/0.1",
  "target": "utiny-vm64-v2",
  "files": ["main.mlang"]
}"#,
    );

    // 1. Multi-error recovery + poison cascade suppression (2 root errors + 1 suppressed cascade)
    let resp1 = session.check(&load_minilang_project(&manifest));
    assert!(!resp1.ok);
    assert_eq!(
        resp1.diagnostics.len(),
        2,
        "expected exactly 2 root diagnostics, got: {:#?}",
        resp1.diagnostics
    );
    assert_eq!(
        resp1.suppressed_cascade_count, 1,
        "expected 1 suppressed cascade from poisoned x: {resp1:#?}"
    );

    let assign_diag = resp1
        .diagnostics
        .iter()
        .find(|d| d.code == "E-MINILANG-TYPE-ASSIGN")
        .expect("E-MINILANG-TYPE-ASSIGN present");
    let arg_diag = resp1
        .diagnostics
        .iter()
        .find(|d| d.code == "E-MINILANG-TYPE-ARG")
        .expect("E-MINILANG-TYPE-ARG present");

    assert_eq!(assign_diag.expected.as_deref(), Some(&json!("f64")));
    assert_eq!(assign_diag.actual.as_deref(), Some(&json!("i32")));
    assert_eq!(assign_diag.anchor.as_deref(), Some("fn:main/let:x"));
    assert_eq!(assign_diag.suppressed_cascade_count, Some(1));
    assert!(!assign_diag.related.is_empty());
    assert!(assign_diag.help.iter().any(|h| h.contains("f64(a)")));
    assert_eq!(
        assign_diag
            .suggestion
            .as_ref()
            .expect("suggestion")
            .replacement,
        "f64(a)"
    );

    assert_eq!(arg_diag.expected.as_deref(), Some(&json!("i32")));
    assert_eq!(arg_diag.actual.as_deref(), Some(&json!("bool")));

    // 2. Pure rustc-grade human, short, and NDJSON CLI output
    let cli_human = run_cli(&["check", "--manifest", manifest.to_str().unwrap()]);
    assert_eq!(cli_human.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&cli_human.stderr);
    assert!(stderr.contains("error[E-MINILANG-TYPE-ASSIGN]:"));
    assert!(stderr.contains("error[E-MINILANG-TYPE-ARG]:"));
    assert!(stderr.contains("--> main.mlang:"));
    assert!(stderr.contains("^^^"));
    assert!(stderr.contains("- ") || stderr.contains("---"));
    assert!(stderr.contains("= help:"));
    assert!(stderr.contains("f64(a)"));
    assert!(stderr.contains("error: aborting due to 2 previous errors"));
    assert!(stderr.contains("utiny --explain E-MINILANG-TYPE-ASSIGN"));

    let cli_short = run_cli(&[
        "check",
        "--error-format",
        "short",
        "--manifest",
        manifest.to_str().unwrap(),
    ]);
    assert_eq!(cli_short.status.code(), Some(1));
    let short_str = String::from_utf8_lossy(&cli_short.stderr);
    assert_eq!(short_str.lines().count(), 2);
    assert!(short_str.contains("error[E-MINILANG-TYPE-ASSIGN]:"));

    let cli_json = run_cli(&[
        "check",
        "--error-format",
        "json",
        "--manifest",
        manifest.to_str().unwrap(),
    ]);
    assert_eq!(cli_json.status.code(), Some(1));
    let json_diags = parse_ndjson_stderr(&cli_json);
    let json_roots = json_diags
        .iter()
        .filter(|d| d["code"] != "N-DIAG-TRUNCATED")
        .count();
    assert_eq!(json_roots, 2);
    assert_eq!(json_diags[0]["code"], "E-MINILANG-TYPE-ASSIGN");
    assert_eq!(json_diags[0]["suggestion"]["replacement"], "f64(a)");

    // 3. Fingerprint stability when comment lines are inserted above
    let fp_assign_v1 = assign_diag.fingerprint.clone().expect("assign fp");
    let fp_arg_v1 = arg_diag.fingerprint.clone().expect("arg fp");
    let line_assign_v1 = assign_diag.location.as_ref().expect("location").line;

    let src_v2 = format!("// comment line 1\n// comment line 2\n/* block */\n{src_v1}");
    proj.write("main.mlang", &src_v2);
    let resp2 = session.check(&load_minilang_project(&manifest));
    assert_eq!(resp2.diagnostics.len(), 2);
    let assign_v2 = resp2
        .diagnostics
        .iter()
        .find(|d| d.code == "E-MINILANG-TYPE-ASSIGN")
        .unwrap();
    let arg_v2 = resp2
        .diagnostics
        .iter()
        .find(|d| d.code == "E-MINILANG-TYPE-ARG")
        .unwrap();
    assert_eq!(
        assign_v2.location.as_ref().unwrap().line,
        line_assign_v1 + 3
    );
    assert_eq!(
        assign_v2.fingerprint.as_deref(),
        Some(fp_assign_v1.as_str())
    );
    assert_eq!(arg_v2.fingerprint.as_deref(), Some(fp_arg_v1.as_str()));

    // 4. Missing semicolon suggestion
    let semi_proj = TempProject::new("diag-semi");
    semi_proj.write(
        "main.mlang",
        "module main;\npub fn main() -> i32 {\n    let a: i32 = 42\n    return a;\n}\n",
    );
    let semi_manifest = semi_proj.write(
        "project.json",
        r#"{"language_profile":"minilang/0.1","target":"utiny-vm64-v2","files":["main.mlang"]}"#,
    );
    let semi_resp = session.check(&load_minilang_project(&semi_manifest));
    assert!(!semi_resp.ok);
    let semi_diag = semi_resp
        .diagnostics
        .iter()
        .find(|d| d.constraint_id.as_deref() == Some("minilang.syntax.semicolon"))
        .expect("minilang.syntax.semicolon diagnostic");
    assert_eq!(semi_diag.code, "E-MINILANG-SYNTAX");
    assert_eq!(
        semi_diag
            .suggestion
            .as_ref()
            .expect("semicolon")
            .replacement,
        ";"
    );

    // 5. `utiny --explain CODE` for ALL 11 E-MINILANG-* codes (Session + CLI)
    let all_codes = [
        "E-MINILANG-SYNTAX",
        "E-MINILANG-BIND",
        "E-MINILANG-TYPE-ASSIGN",
        "E-MINILANG-TYPE-ARG",
        "E-MINILANG-TYPE-OP",
        "E-MINILANG-TYPE-RETURN",
        "E-MINILANG-TYPE-FIELD",
        "E-MINILANG-IMPORT",
        "E-MINILANG-UNEXPORTED",
        "E-MINILANG-RETURN",
        "E-MINILANG-ENTRY",
    ];
    for code in all_codes {
        let rule = session
            .explain(code, Some("minilang/0.1"))
            .unwrap_or_else(|| panic!("explain missing for {code}"));
        assert_eq!(rule.code, code);
        assert!(!rule.summary.is_empty());
        assert!(!rule.rule.is_empty());
    }
    let cli_ex = run_cli(&[
        "--explain",
        "E-MINILANG-TYPE-ASSIGN",
        "--profile",
        "minilang/0.1",
    ]);
    assert_eq!(cli_ex.status.code(), Some(0));
    let ex_stdout = String::from_utf8_lossy(&cli_ex.stdout);
    assert!(ex_stdout.contains("E-MINILANG-TYPE-ASSIGN"));
}

// ============================================================================
// 3. TEST-SPI-MINILANG-GRAPH-PAR-01
// ============================================================================
#[test]
fn test_spi_minilang_graph_par_01_dag_cycle_parallel_and_early_cutoff() {
    let proj = TempProject::new("graph-par");
    let cache_dir = proj.path(".utiny-cache");

    let leaf_v1 = r#"module leaf;

fn secret(x: i32) -> i32 {
    return x + 10;
}

pub fn compute(x: i32) -> i32 {
    return secret(x);
}
"#;
    let leaf_v2 = r#"module leaf;

fn secret(x: i32) -> i32 {
    return x + 25;
}

pub fn compute(x: i32) -> i32 {
    return secret(x);
}
"#;
    let mid_src = r#"module mid;
import leaf;

pub fn transform(x: i32) -> i32 {
    return leaf::compute(x) * 2;
}
"#;
    let app_src = r#"module app;
import mid;

pub fn main() -> i32 {
    return mid::transform(5);
}
"#;
    let manifest_json = r#"{
  "language_profile": "minilang/0.1",
  "target": "utiny-vm64-v2",
  "modules": [
    {"id": "leaf", "dir": "leaf", "files": ["leaf/leaf.mlang"]},
    {"id": "mid", "dir": "mid", "files": ["mid/mid.mlang"]},
    {"id": "app", "dir": "app", "files": ["app/app.mlang"]}
  ],
  "stdlib": false
}"#;

    proj.write("leaf/leaf.mlang", leaf_v1);
    proj.write("mid/mid.mlang", mid_src);
    proj.write("app/app.mlang", app_src);
    let manifest = proj.write("project.json", manifest_json);

    // 1. `utiny graph --format json|dot|text` for 3-module DAG (app -> mid -> leaf)
    let cli_graph = run_cli(&[
        "graph",
        "--manifest",
        manifest.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(cli_graph.status.code(), Some(0));
    let graph_json: Value = serde_json::from_slice(&cli_graph.stdout).expect("graph json");
    assert_eq!(graph_json["schema_version"], "utiny.graph.v1");
    assert_eq!(graph_json["cycles"], json!([]));
    assert_eq!(
        graph_json["topo_layers"],
        json!([["leaf"], ["mid"], ["app"]])
    );

    let cli_dot = run_cli(&[
        "graph",
        "--manifest",
        manifest.to_str().unwrap(),
        "--format",
        "dot",
    ]);
    assert_eq!(cli_dot.status.code(), Some(0));
    let dot = String::from_utf8_lossy(&cli_dot.stdout);
    assert!(dot.contains("digraph utiny_dependencies"));
    assert!(dot.contains("\"app\" -> \"mid\" [label=\"imports\"]"));
    assert!(dot.contains("\"mid\" -> \"leaf\" [label=\"imports\"]"));

    // 2. E-DEP-CYCLE detection when circular import `leaf -> app` is introduced
    proj.write(
        "leaf/leaf.mlang",
        "module leaf;\nimport app;\npub fn compute(x: i32) -> i32 { return x + 1; }\n",
    );
    let cyc_graph = run_cli(&[
        "graph",
        "--manifest",
        manifest.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(cyc_graph.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&cyc_graph.stderr).contains("E-DEP-CYCLE"));

    let cyc_check = run_cli(&[
        "check",
        "--manifest",
        manifest.to_str().unwrap(),
        "--error-format",
        "json",
    ]);
    assert_eq!(cyc_check.status.code(), Some(1));
    let cyc_diags = parse_ndjson_stderr(&cyc_check);
    assert!(cyc_diags.iter().any(|d| d["code"] == "E-DEP-CYCLE"));

    // Restore acyclic leaf_v1
    proj.write("leaf/leaf.mlang", leaf_v1);

    // 3. Parallel --jobs 1 vs --jobs 2 vs --jobs 4 byte-identical .utir artifacts
    let mut par_bytes = Vec::new();
    for jobs in ["1", "2", "4"] {
        let out_path = proj.path(&format!("par_j{jobs}.utir"));
        let out = run_cli(&[
            "build",
            "--full",
            "--jobs",
            jobs,
            "--manifest",
            manifest.to_str().unwrap(),
            "--out",
            out_path.to_str().unwrap(),
        ]);
        assert_eq!(out.status.code(), Some(0));
        par_bytes.push(fs::read(&out_path).expect("read par utir"));
    }
    assert_eq!(par_bytes[0], par_bytes[1], "--jobs 1 != --jobs 2 artifact");
    assert_eq!(par_bytes[0], par_bytes[2], "--jobs 1 != --jobs 4 artifact");

    // 4. Cross-process persistent --cache-dir Early Cutoff
    let inp1 = load_minilang_project(&manifest);
    let cold_res = Session::with_cache_dir(cache_dir.clone())
        .with_jobs(4)
        .build(&inp1)
        .expect("cold build");
    assert_eq!(cold_res.reuse.modules.misses, 3);
    assert_eq!(cold_res.reuse.modules.hits, 0);

    let warm_res = Session::with_cache_dir(cache_dir.clone())
        .with_jobs(4)
        .build(&inp1)
        .expect("warm build");
    assert_eq!(warm_res.reuse.modules.hits, 3);
    assert_eq!(warm_res.reuse.modules.misses, 0);

    // Edit ONLY leaf's private helper body (InterfaceDigest UNCHANGED!)
    proj.write("leaf/leaf.mlang", leaf_v2);
    let inp2 = load_minilang_project(&manifest);
    let ec_res = Session::with_cache_dir(cache_dir.clone())
        .with_jobs(4)
        .build(&inp2)
        .expect("early cutoff build");
    assert_eq!(ec_res.reuse.modules.early_cutoffs, 1);
    assert_eq!(ec_res.reuse.modules.hits, 2);
    assert_eq!(ec_res.reuse.modules.misses, 1);

    // Build to disk via CLI & verify Early Cutoff artifact executes to 60 and matches --full --jobs 1!
    let ec_out = proj.path("ec.utir");
    let full_out = proj.path("full_v2.utir");
    let ec_cli = run_cli(&[
        "build",
        "--cache-dir",
        cache_dir.to_str().unwrap(),
        "--jobs",
        "4",
        "--manifest",
        manifest.to_str().unwrap(),
        "--out",
        ec_out.to_str().unwrap(),
    ]);
    assert_eq!(ec_cli.status.code(), Some(0));
    let full_cli = run_cli(&[
        "build",
        "--full",
        "--jobs",
        "1",
        "--manifest",
        manifest.to_str().unwrap(),
        "--out",
        full_out.to_str().unwrap(),
    ]);
    assert_eq!(full_cli.status.code(), Some(0));
    let ec_bytes = fs::read(&ec_out).unwrap();
    let full_bytes = fs::read(&full_out).unwrap();
    assert_eq!(digest_bytes(&ec_bytes), digest_bytes(&full_bytes));
    assert_eq!(ec_bytes, full_bytes);

    let ec_run = run_cli(&["run", "--artifact", ec_out.to_str().unwrap()]);
    assert_eq!(ec_run.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&ec_run.stdout).contains("language_result: 60"));

    // 5. Contrast: changing leaf's PUBLIC exported signature invalidates downstream `mid`!
    proj.write(
        "leaf/leaf.mlang",
        "module leaf;\npub fn compute(x: i32) -> i64 { return i64(x + 25); }\n",
    );
    let sig_change_check = run_cli(&[
        "check",
        "--cache-dir",
        cache_dir.to_str().unwrap(),
        "--error-format",
        "json",
        "--jobs",
        "4",
        "--manifest",
        manifest.to_str().unwrap(),
    ]);
    assert_eq!(sig_change_check.status.code(), Some(1));
    let sig_diags = parse_ndjson_stderr(&sig_change_check);
    assert!(
        sig_diags
            .iter()
            .any(|d| d["code"] == "E-MINILANG-TYPE-RETURN" || d["code"] == "E-MINILANG-TYPE-OP"),
        "expected downstream type error after upstream public signature change: {sig_diags:#?}"
    );
}

// ============================================================================
// 4. TEST-SPI-MINILANG-ADVERSARIAL-01
// ============================================================================
#[test]
fn test_spi_minilang_adversarial_01_malformed_truncated_garbage_never_panics_or_hangs() {
    let session = Session::new().with_cache_mode(CacheMode::Full);
    let deep_parens = format!(
        "module main; pub fn main() -> i32 {{ return {}1{}; }}",
        "(".repeat(128),
        ")".repeat(128)
    );
    let repeated_broken = format!(
        "module main; pub fn main() -> i32 {{ {} return 0; }}",
        "let = ; ".repeat(300)
    );
    let cases: Vec<(&str, String)> = vec![
        ("empty", "".to_owned()),
        ("unterminated_block_comment", "module main; /* never closed".to_owned()),
        ("unclosed_braces", "fn main( -> {{{{{(((((".to_owned()),
        (
            "garbage_unicode_symbols",
            "@@@ ### $$$ λ 日本語 \0 fn !!! ;; }}}} let = = =".to_owned(),
        ),
        (
            "truncated_keywords",
            "import ; module ; struct { : } fn ( : ) -> { if while return".to_owned(),
        ),
        (
            "recursive_struct_cycle",
            "module main;\nstruct A { b: B }\nstruct B { a: A }\npub fn main() -> i32 { return 0; }\n"
                .to_owned(),
        ),
        (
            "bad_main_signature",
            "module main;\npub fn main(x: i32) -> f64 { return f64(x); }\n".to_owned(),
        ),
        (
            "missing_return",
            "module main;\npub fn main() -> i32 { if true { return 1; } }\n".to_owned(),
        ),
        ("deep_parens", deep_parens),
        ("repeated_broken_stmts", repeated_broken),
    ];

    for (name, src) in &cases {
        let proj = TempProject::new(&format!("adv-{name}"));
        proj.write("main.mlang", src);
        let manifest = proj.write(
            "project.json",
            r#"{"language_profile":"minilang/0.1","target":"utiny-vm64-v2","files":["main.mlang"]}"#,
        );
        let start = Instant::now();
        let resp = session.check(&load_minilang_project(&manifest));
        assert!(
            start.elapsed().as_secs() < 5,
            "adversarial case {name} took too long"
        );
        if *name == "deep_parens" {
            assert!(resp.ok, "deep_parens failed: {resp:#?}");
        } else if *name == "empty" {
            assert!(resp.ok, "empty check failed: {resp:#?}");
            let build_err = session
                .build(&load_minilang_project(&manifest))
                .expect_err("empty minilang project must fail build");
            assert!(
                build_err
                    .diagnostics
                    .iter()
                    .any(|d| d.code == "E-LINK-ENTRY"),
                "expected E-LINK-ENTRY on empty build: {build_err:#?}"
            );
        } else {
            assert!(!resp.ok, "adversarial case {name} expected failure");
            assert!(!resp.diagnostics.is_empty());
            assert!(
                resp.diagnostics.iter().all(|d| {
                    d.code.starts_with("E-MINILANG-")
                        || d.code.starts_with("E-CHECK-")
                        || d.code.starts_with("W-")
                }),
                "adversarial case {name} produced unexpected diagnostics: {:#?}",
                resp.diagnostics
            );
        }
    }
}

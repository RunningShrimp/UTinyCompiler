//! Acceptance & Strict TDD Suite for `utiny-bridge-rust` (`TEST-V2-BRIDGE-RUST-01..08`).

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use utiny_backend_llvm::spi::EmitKind;
use utiny_base::workspace_model::{Manifest, TARGET_NATIVE};
use utiny_compiler::{ProjectInput, Session};
use utiny_driver::artifact_io::NativeBuildRequest;
use utiny_frontends::profiles::RUST2024_PROFILE;

const ALL_RUST_BRIDGE_CODES: &[&str] = &[
    "E-RUST-SYNTAX",
    "E-RUST-MACRO-DEPTH",
    "E-RUST-BIND",
    "E-RUST-TYPE",
    "E-RUST-USE-AFTER-MOVE",
    "E-RUST-BORROW-CONFLICT",
    "E-RUST-BORROW-MUT-REQUIRED",
    "E-RUST-DANGLING-BORROW",
    "E-RUST-LIFETIME",
    "E-RUST-NON-EXHAUSTIVE-MATCH",
    "E-RUST-TRAIT-BOUND",
    "E-RUST-TRAIT-MISSING-METHOD",
    "E-RUST-VISIBILITY",
    "E-RUST-TRY-TYPE",
    "E-RUST-MISSING-RETURN",
    "E-RUST-CONST-DIV-ZERO",
    "E-RUST-CONST-BOUNDS",
    "E-RUST-COMPILE",
    "W-RUST-UNUSED-VAR",
    "W-RUST-UNUSED-MUT",
    "W-RUST-DEAD-CODE",
    "W-RUST-UNREACHABLE",
    "W-RUST-UNREACHABLE-PATTERN",
    "W-RUST-UNUSED-IMPORT",
    "W-RUST-LINT",
];

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-bridge-rust-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&full, contents).expect("write file");
        full
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    fn single_file(tag: &str, src: &str) -> (Self, ProjectInput) {
        let p = Self::new(tag);
        p.write("src/main.rs", src);
        let manifest = Manifest {
            language_profile: RUST2024_PROFILE.to_owned(),
            target: TARGET_NATIVE.to_owned(),
            files: vec!["src/main.rs".to_owned()],
        };
        let input = ProjectInput::from_manifest(p.0.clone(), manifest);
        (p, input)
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn utiny")
}

fn build_and_run_utiny(tag: &str, src: &str, opt_level: u8) -> (Option<i32>, String) {
    let (p, input) = TempProject::single_file(tag, src);
    let exe = p.path("out.bin");
    let req = NativeBuildRequest {
        emit: EmitKind::Executable,
        opt_level,
        cache_dir: Some(p.path(".cache")),
        ..NativeBuildRequest::default()
    };
    Session::new()
        .build_native_artifact(&input, &exe, &req)
        .unwrap_or_else(|e| {
            panic!(
                "utiny build failed for {tag} (-O{opt_level}): {:#?}",
                e.diagnostics
            )
        });
    let out = Command::new(&exe).output().expect("run utiny binary");
    (
        out.status.code(),
        String::from_utf8(out.stdout).expect("utf8 stdout"),
    )
}

fn build_and_run_rustc(tag: &str, src: &str) -> (Option<i32>, String) {
    let p = TempProject::new(&format!("oracle-{tag}"));
    let rs = p.write("main.rs", src);
    let exe = p.path("oracle.bin");
    let comp = Command::new("rustc")
        .args([
            "--edition",
            "2024",
            rs.to_str().unwrap(),
            "-o",
            exe.to_str().unwrap(),
        ])
        .output()
        .expect("spawn rustc");
    assert!(
        comp.status.success(),
        "rustc oracle compile failed for {tag}:\n{}",
        String::from_utf8_lossy(&comp.stderr)
    );
    let out = Command::new(&exe).output().expect("run oracle binary");
    (
        out.status.code(),
        String::from_utf8(out.stdout).expect("utf8 stdout"),
    )
}

#[test]
fn test_v2_bridge_rust_01_ownership_borrow_and_lifetime_diagnostics() {
    let cases = [
        (
            "uam",
            "fn main() { let v = vec![1, 2, 3]; let w = v; println!(\"{} {}\", v.len(), w.len()); }",
            "E-RUST-USE-AFTER-MOVE",
            "rustc[E0382]",
        ),
        (
            "borrow-conflict",
            "fn main() { let mut v = vec![1, 2]; let r = &v; v.push(3); println!(\"{}\", r.len()); }",
            "E-RUST-BORROW-CONFLICT",
            "rustc[E0502]",
        ),
        (
            "mut-req",
            "fn main() { let x = 1; x = 2; println!(\"{x}\"); }",
            "E-RUST-BORROW-MUT-REQUIRED",
            "rustc[E0384]",
        ),
        (
            "dangling",
            "fn dangle() -> &i32 { let x = 1; &x } fn main() { let _ = dangle(); }",
            "E-RUST-DANGLING-BORROW",
            "rustc[E0106]", // rustc may emit E0106 (missing lifetime) or E0515
        ),
        (
            "dangling-local",
            "fn dangle<'a>() -> &'a i32 { let x = 1; &x } fn main() { let _ = dangle(); }",
            "E-RUST-DANGLING-BORROW",
            "rustc[E0515]",
        ),
        (
            "lifetime",
            "fn pick<'a, 'b>(x: &'a str, y: &'b str) -> &'a str { let _ = x; y } fn main() { let _ = pick(\"a\", \"b\"); }",
            "E-RUST-LIFETIME",
            "rustc[E",
        ),
    ];
    for (tag, src, expected_code, expected_note) in cases {
        let (_p, input) = TempProject::single_file(tag, src);
        let out = Session::new().check(&input);
        assert!(!out.ok, "{tag} must fail");
        if tag == "dangling" {
            let hit = out
                .diagnostics
                .iter()
                .find(|d| d.code == "E-RUST-LIFETIME" || d.code == "E-RUST-DANGLING-BORROW");
            assert!(hit.is_some(), "{tag} diagnostics: {:#?}", out.diagnostics);
            continue;
        }
        let diag = out
            .diagnostics
            .iter()
            .find(|d| d.code == expected_code)
            .unwrap_or_else(|| {
                panic!(
                    "{tag}: expected {expected_code}, got {:#?}",
                    out.diagnostics
                )
            });
        if tag == "lifetime" {
            assert!(
                diag.related.len() >= 2 && diag.help.iter().any(|h| h.contains("'b: 'a")),
                "{tag}: expected related lifetime spans and 'b: 'a help, got: {diag:#?}"
            );
            assert!(diag.primary.is_some(), "{tag}: expected primary span");
            continue;
        }
        assert!(
            diag.note.iter().any(|n| n.contains(expected_note)),
            "{tag}: expected note containing {expected_note}, got {:?}",
            diag.note
        );
        assert!(diag.primary.is_some(), "{tag}: expected primary span");
    }
}

#[test]
fn test_v2_bridge_rust_02_type_trait_exhaustiveness_visibility_and_const_errors() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "match",
            "enum Color { Red, Blue } fn f(c: Color) -> i32 { match c { Color::Red => 1 } } fn main() { let _ = f(Color::Red); }",
            "E-RUST-NON-EXHAUSTIVE-MATCH",
        ),
        (
            "trait-bound",
            "trait Greet { fn hi(&self); } struct S; fn call<T: Greet>(x: &T) { x.hi(); } fn main() { call(&S); }",
            "E-RUST-TRAIT-BOUND",
        ),
        (
            "trait-missing",
            "trait Speak { fn say(&self) -> i32; } struct Dog; impl Speak for Dog {} fn main() { let _ = Dog; }",
            "E-RUST-TRAIT-MISSING-METHOD",
        ),
        (
            "visibility",
            "mod m { fn hidden() -> i32 { 1 } } fn main() { let _ = m::hidden(); }",
            "E-RUST-VISIBILITY",
        ),
        (
            "bind",
            "fn main() { let count = 1; let _ = cont; }",
            "E-RUST-BIND",
        ),
        (
            "type",
            "fn main() { let x: i64 = 1_i32; let _ = x; }",
            "E-RUST-TYPE",
        ),
        (
            "missing-ret",
            "fn f(c: bool) -> i32 { if c { return 1; } } fn main() { let _ = f(true); }",
            "E-RUST-MISSING-RETURN",
        ),
        (
            "missing-ret-unit",
            "fn f() -> i32 {} fn main() { let _ = f(); }",
            "E-RUST-TYPE",
        ),
        (
            "const-div",
            "fn main() { let _ = 10 / 0; }",
            "E-RUST-CONST-DIV-ZERO",
        ),
        (
            "const-bounds",
            "fn main() { let a = [1, 2, 3]; let _ = a[5]; }",
            "E-RUST-CONST-BOUNDS",
        ),
        ("syntax", "fn main() { let x = ; }", "E-RUST-SYNTAX"),
        (
            "macro-depth",
            "macro_rules! inf { ($x:expr) => { inf!($x) }; } fn main() { inf!(1); }",
            "E-RUST-MACRO-DEPTH",
        ),
    ];
    for (tag, src, expected) in cases {
        let (_p, input) = TempProject::single_file(tag, src);
        let out = Session::new().check(&input);
        assert!(!out.ok, "{tag} must fail");
        assert!(
            out.diagnostics.iter().any(|d| d.code == *expected),
            "{tag}: expected {expected}, got {:#?}",
            out.diagnostics
        );
    }
}

#[test]
fn test_v2_bridge_rust_03_warnings_and_deny_warnings_blocks_publish() {
    let p = TempProject::new("warnings");
    p.write(
        "src/main.rs",
        r#"use std::collections::BTreeMap;

fn never_called() -> i32 { 7 }

fn demo(x: i32) -> i32 {
    let unused_val = 123;
    let mut r = x + 1;
    let _ = match r {
        _ => 1,
        2 => 2,
    };
    return r;
    let dead = 99;
    dead
}

fn main() {
    println!("{}", demo(5));
}
"#,
    );
    p.write(
        "project.json",
        r#"{"language_profile":"rust2024/0.1","target":"native","files":["src/main.rs"]}"#,
    );
    let input = ProjectInput::from_manifest_file(p.path("project.json")).unwrap();
    let out = Session::new().check(&input);
    assert!(
        out.ok,
        "warnings alone must pass without --deny-warnings: {:#?}",
        out.diagnostics
    );
    for w in [
        "W-RUST-UNUSED-VAR",
        "W-RUST-UNUSED-MUT",
        "W-RUST-DEAD-CODE",
        "W-RUST-UNREACHABLE",
        "W-RUST-UNREACHABLE-PATTERN",
        "W-RUST-UNUSED-IMPORT",
    ] {
        assert!(
            out.diagnostics
                .iter()
                .any(|d| d.code == w && d.is_warning()),
            "missing warning {w} in {:#?}",
            out.diagnostics
        );
    }

    let art = p.path("blocked.bin");
    let deny = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--deny-warnings",
            "--out",
            art.to_str().unwrap(),
        ],
    );
    assert_eq!(deny.status.code(), Some(1));
    assert!(
        !art.exists(),
        "--deny-warnings must block native binary publication"
    );
}

#[test]
fn test_v2_bridge_rust_04_real_rust_features_differential_vs_rustc() {
    struct FileGuard(PathBuf);
    impl Drop for FileGuard {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let fs_path = std::env::temp_dir().join(format!("utiny-bridge-fs-{}.txt", std::process::id()));
    let _fs_guard = FileGuard(fs_path.clone());
    let src = format!(
        r#"use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::rc::Rc;
use std::thread;

macro_rules! sum_all {{
    ($($x:expr),+ $(,)?) => {{{{
        let mut acc = 0;
        $(acc += $x;)+
        acc
    }}}};
}}

fn apply_hrtb<F: for<'a> Fn(&'a i32) -> i32>(v: i32, f: F) -> i32 {{
    f(&v)
}}

fn main() {{
    let raw_val = unsafe {{
        let x: i32 = 10;
        let p: *const i32 = &x;
        *p + 5
    }};
    let hrtb = apply_hrtb(7, |r| *r * 3);
    let handle = thread::spawn(|| sum_all!(1, 2, 3, 4));
    let tsum = handle.join().unwrap();
    let shared = Rc::new(RefCell::new(0));
    *shared.borrow_mut() += raw_val + hrtb + tsum;
    let mut map = HashMap::new();
    map.insert("total", *shared.borrow());
    let path = {fs_path:?};
    fs::write(path, format!("{{}}", map["total"])).unwrap();
    let back = fs::read_to_string(path).unwrap();
    let _ = fs::remove_file(path);
    println!("total={{back}}");
}}
"#
    );
    let (code_o0, out_o0) = build_and_run_utiny("diff-o0", &src, 0);
    let (code_o2, out_o2) = build_and_run_utiny("diff-o2", &src, 2);
    let (code_rs, out_rs) = build_and_run_rustc("diff-rs", &src);
    assert_eq!(code_o0, Some(0));
    assert_eq!(code_o0, code_o2);
    assert_eq!(code_o0, code_rs);
    assert_eq!(out_o0, "total=46\n");
    assert_eq!(out_o0, out_o2);
    assert_eq!(out_o0, out_rs);
}

#[test]
fn test_v2_bridge_rust_05_cargo_multifile_discovery_graph_and_editions() {
    let p = TempProject::new("cargo-multi");
    p.write(
        "Cargo.toml",
        "[package]\nname = \"bridge_app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    p.write(
        "src/math.rs",
        "pub fn fib(n: i32) -> i32 { if n <= 1 { n } else { fib(n - 1) + fib(n - 2) } }\n",
    );
    p.write("src/lib.rs", "pub mod math;\n");
    p.write(
        "src/main.rs",
        "use bridge_app::math::fib;\nfn main() { println!(\"fib10={}\", fib(10)); }\n",
    );

    let chk = run_cli(&p.0, &["check", "--root", "."]);
    assert_eq!(
        chk.status.code(),
        Some(0),
        "cargo check failed: {}",
        String::from_utf8_lossy(&chk.stderr)
    );

    let exe = p.path("bridge_app.bin");
    let bld = run_cli(
        &p.0,
        &["build", "--root", ".", "--out", exe.to_str().unwrap()],
    );
    assert_eq!(
        bld.status.code(),
        Some(0),
        "cargo build failed: {}",
        String::from_utf8_lossy(&bld.stderr)
    );
    let run = Command::new(&exe).output().expect("run cargo app");
    assert_eq!(run.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&run.stdout), "fib10=55\n");

    let graph = run_cli(&p.0, &["graph", "--root", ".", "--format", "json"]);
    assert_eq!(
        graph.status.code(),
        Some(0),
        "graph failed: {}",
        String::from_utf8_lossy(&graph.stderr)
    );
    let gtext = String::from_utf8_lossy(&graph.stdout);
    assert!(
        gtext.contains("math"),
        "expected math in graph JSON:\n{gtext}"
    );

    // Verify --std 2021 and --std 2024 accepted.
    let p21 = TempProject::new("ed2021");
    p21.write(
        "src/main.rs",
        "fn main() { let x = 1; println!(\"{x}\"); }\n",
    );
    p21.write(
        "project.json",
        r#"{"language_profile":"rust","target":"native","files":["src/main.rs"]}"#,
    );
    for ed in ["2021", "2024"] {
        let out = run_cli(
            &p21.0,
            &["check", "--manifest", "project.json", "--std", ed],
        );
        assert_eq!(
            out.status.code(),
            Some(0),
            "--std {ed} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn test_v2_bridge_rust_06_explain_coverage_and_uniqueness() {
    let session = Session::new();
    let mut seen = BTreeSet::new();
    for code in ALL_RUST_BRIDGE_CODES {
        assert!(seen.insert(*code), "duplicate code in list: {code}");
        let rule = session
            .explain(code, Some("rust"))
            .unwrap_or_else(|| panic!("missing explain rule for {code}"));
        assert!(!rule.summary.trim().is_empty(), "empty summary for {code}");
        assert!(!rule.rule.trim().is_empty(), "empty rule for {code}");
        assert!(!rule.examples.is_empty(), "missing examples for {code}");
        assert!(
            !rule.examples[0].bad.trim().is_empty(),
            "empty bad for {code}"
        );
        assert!(
            !rule.examples[0].good.trim().is_empty(),
            "empty good for {code}"
        );
        assert!(rule.examples[0].note.is_some(), "missing note for {code}");
    }
}

#[test]
fn test_v2_bridge_rust_07_jobs_parity_and_pure_ndjson_diagnostics() {
    let p = TempProject::new("jobs-parity");
    p.write(
        "src/main.rs",
        "fn helper(n: i32) -> i32 { n * 2 + 1 }\nfn main() { println!(\"{}\", helper(20)); }\n",
    );
    p.write(
        "project.json",
        r#"{"language_profile":"rust","target":"native","files":["src/main.rs"]}"#,
    );
    let mut outputs = Vec::new();
    for jobs in ["1", "4"] {
        let exe = p.path(&format!("app_j{jobs}.bin"));
        let b = run_cli(
            &p.0,
            &[
                "build",
                "--manifest",
                "project.json",
                "--jobs",
                jobs,
                "--out",
                exe.to_str().unwrap(),
            ],
        );
        assert_eq!(
            b.status.code(),
            Some(0),
            "build --jobs {jobs} failed: {}",
            String::from_utf8_lossy(&b.stderr)
        );
        let r = Command::new(&exe).output().expect("run binary");
        outputs.push((r.status.code(), r.stdout));
    }
    assert_eq!(outputs[0], outputs[1]);
    assert_eq!(String::from_utf8_lossy(&outputs[0].1), "41\n");

    // Verify pure NDJSON diagnostic output (zero Agent/MCP fields).
    let pb = TempProject::new("ndjson");
    pb.write("src/main.rs", "fn main() { let x: i32 = \"nope\"; }\n");
    pb.write(
        "project.json",
        r#"{"language_profile":"rust","target":"native","files":["src/main.rs"]}"#,
    );
    let res = run_cli(
        &pb.0,
        &[
            "check",
            "--manifest",
            "project.json",
            "--error-format",
            "json-compact",
        ],
    );
    assert_eq!(res.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&res.stderr);
    let mut parsed = 0;
    for line in stderr.lines().filter(|l| !l.trim().is_empty()) {
        let v: Value = serde_json::from_str(line).unwrap_or_else(|e| {
            panic!("invalid NDJSON line: {e}: {line}");
        });
        for forbidden in ["agent", "mcp", "tool_calls", "suggested_actions"] {
            assert!(
                v.get(forbidden).is_none(),
                "forbidden Agent key `{forbidden}` in NDJSON: {line}"
            );
        }
        parsed += 1;
    }
    assert!(parsed >= 1, "expected at least 1 NDJSON diagnostic line");
}

#[test]
fn test_v2_bridge_rust_08_malformed_inputs_never_panic() {
    let malformed = [
        "",
        "fn main(",
        "fn main() { let x = ; match { => } }",
        "struct S { a: , b: [i32; } enum E { A( ",
        "fn main() { \"unterminated string",
        "fn main() { /* nested /* unclosed comment",
        "fn main() { '",
        "impl Trait for { fn f(&mut self -> { 1 + * / % } }",
        "use a::{b::{c::{",
        "fn f<'a, 'b: >(x: &'a ) -> &' { & }",
    ];
    for (i, bad) in malformed.iter().enumerate() {
        let (_p, input) = TempProject::single_file(&format!("fuzz-{i}"), bad);
        let out = Session::new().check(&input);
        if !bad.is_empty() {
            assert!(!out.ok, "malformed input {i} must fail: {bad:?}");
        }
    }
}

#[test]
fn test_v2_bridge_rust_09_llvm_ir_and_lto_version_skew() {
    let src =
        "pub fn add(a: i32, b: i32) -> i32 { a + b }\nfn main() { println!(\"{}\", add(2, 3)); }\n";
    let (p, input) = TempProject::single_file("llvm-ir-o2", src);

    let ll = p.path("out.ll");
    let req_ir = NativeBuildRequest {
        emit: EmitKind::LlvmIr,
        opt_level: 2,
        cache_dir: Some(p.path(".cache-ir")),
        ..NativeBuildRequest::default()
    };
    Session::new()
        .build_native_artifact(&input, &ll, &req_ir)
        .expect("pure Rust --emit llvm-ir -O2 must succeed verbatim");
    let ir_text = fs::read_to_string(&ll).expect("read out.ll");
    assert!(
        ir_text.contains("define "),
        "expected LLVM IR define:\n{}",
        &ir_text[..ir_text.len().min(300)]
    );

    let ll_lto = p.path("out_lto.ll");
    let req_ir_lto = NativeBuildRequest {
        emit: EmitKind::LlvmIr,
        lto: true,
        cache_dir: Some(p.path(".cache-ir-lto")),
        ..NativeBuildRequest::default()
    };
    let err_ir = Session::new()
        .build_native_artifact(&input, &ll_lto, &req_ir_lto)
        .expect_err("pure Rust --emit llvm-ir --lto must fail on LLVM version skew");
    assert!(
        err_ir
            .diagnostics
            .iter()
            .any(|d| d.code == "E-NATIVE-TOOLCHAIN-FAILED"),
        "expected E-NATIVE-TOOLCHAIN-FAILED, got: {:#?}",
        err_ir.diagnostics
    );
    assert!(
        !ll_lto.exists(),
        "rejected llvm-ir --lto must not publish output"
    );

    let exe_lto = p.path("out_lto.bin");
    let req_exe_lto = NativeBuildRequest {
        emit: EmitKind::Executable,
        lto: true,
        cache_dir: Some(p.path(".cache-exe-lto")),
        ..NativeBuildRequest::default()
    };
    let err_exe = Session::new()
        .build_native_artifact(&input, &exe_lto, &req_exe_lto)
        .expect_err("pure Rust --emit exe --lto must fail on LLVM version skew");
    assert!(
        err_exe
            .diagnostics
            .iter()
            .any(|d| d.code == "E-NATIVE-TOOLCHAIN-FAILED"),
        "expected E-NATIVE-TOOLCHAIN-FAILED, got: {:#?}",
        err_exe.diagnostics
    );
    assert!(
        !exe_lto.exists(),
        "rejected exe --lto must not publish output"
    );
}

#[test]
fn test_v2_bridge_rust_10_pure_bin_obj_and_ir_no_dead_code_main() {
    let src = "fn main() { println!(\"hi\"); }\n";
    let (p, input) = TempProject::single_file("bin-obj-ir", src);
    for (emit, name) in [(EmitKind::Object, "main.o"), (EmitKind::LlvmIr, "main.ll")] {
        let out_path = p.path(name);
        let req = NativeBuildRequest {
            emit,
            cache_dir: Some(p.path(&format!(".cache-{name}"))),
            ..NativeBuildRequest::default()
        };
        let res = Session::new()
            .build_native_artifact(&input, &out_path, &req)
            .unwrap_or_else(|e| panic!("pure bin {name} failed: {:#?}", e.diagnostics));
        assert!(out_path.exists(), "missing output {name}");
        assert!(
            !res.warnings
                .iter()
                .any(|w| w.code == "W-RUST-DEAD-CODE" && w.message.contains("main")),
            "unexpected dead_code warning on main for {name}: {:#?}",
            res.warnings
        );
    }
}

#[test]
fn test_v2_bridge_rust_11_cargo_digest_lockfile_isolation_and_hyphen_pkg() {
    use std::collections::BTreeMap;
    use utiny_base::diagnostic::DiagnosticLimits;
    use utiny_base::workspace_model::DiscoveryMode;
    use utiny_frontends::registry::FrontendRegistry;
    use utiny_frontends::spi::{BridgeBuildKind, BridgeCompileContext};

    let p = TempProject::new("cargo-lock-iso");
    p.write(
        "Cargo.toml",
        "[package]\nname = \"my-hyphen-app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    p.write(
        "build.rs",
        "fn main() { println!(\"cargo:rerun-if-changed=build.rs\"); }\n",
    );
    p.write("src/main.rs", "fn main() { println!(\"hyphen-ok\"); }\n");

    let chk = run_cli(&p.0, &["check", "--root", "."]);
    assert_eq!(
        chk.status.code(),
        Some(0),
        "check failed: {}",
        String::from_utf8_lossy(&chk.stderr)
    );
    assert!(
        !p.path("Cargo.lock").exists(),
        "utiny check must not create Cargo.lock in source directory"
    );

    let exe = p.path("hyphen.bin");
    let bld = run_cli(
        &p.0,
        &["build", "--root", ".", "--out", exe.to_str().unwrap()],
    );
    assert_eq!(
        bld.status.code(),
        Some(0),
        "build failed: {}",
        String::from_utf8_lossy(&bld.stderr)
    );
    assert!(
        !p.path("Cargo.lock").exists(),
        "utiny build must not create Cargo.lock in source directory"
    );
    let run = Command::new(&exe).output().expect("run hyphen.bin");
    assert_eq!(String::from_utf8_lossy(&run.stdout), "hyphen-ok\n");

    // Check digest sensitivity to Cargo.toml, build.rs, and Cargo.lock.
    let rust_fe = FrontendRegistry::builtin()
        .get("rust")
        .expect("rust frontend registered");
    let bridge = rust_fe.as_upstream_bridge().expect("upstream bridge");
    let digest_of = |dir: &Path| -> String {
        use utiny_base::source::{CapturedFile, Snapshot, digest_bytes};
        use utiny_base::workspace_model::{ModuleSnapshot, WorkspaceSnapshot};

        let main_bytes = fs::read(dir.join("src/main.rs")).expect("read main.rs");
        let main_digest = digest_bytes(&main_bytes);
        let module = ModuleSnapshot {
            module_id: "my-hyphen-app".to_owned(),
            language_profile: "rust2024/0.1".to_owned(),
            dir: None,
            files: vec!["src/main.rs".to_owned()],
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
        };
        let ws = WorkspaceSnapshot {
            snapshot: Snapshot {
                id: "snap".to_owned(),
                files: vec![CapturedFile {
                    logical_path: "src/main.rs".to_owned(),
                    bytes: main_bytes,
                    digest: main_digest,
                }],
                diagnostics: Vec::new(),
            },
            discovery: DiscoveryMode::CargoToml,
            module_path: None,
            modules: vec![module.clone()],
            headers: Vec::new(),
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
            stdlib: false,
            entry_module: Some("my-hyphen-app".to_owned()),
            forced_includes: Vec::new(),
            language_standard: Some("2024".to_owned()),
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
            root_dir: Some(dir.to_string_lossy().into_owned()),
        };
        let deps = BTreeMap::new();
        let ctx = BridgeCompileContext {
            workspace: &ws,
            module: &module,
            target_triple: "x86_64-unknown-linux-gnu",
            sysroot: None,
            freestanding: false,
            opt_level: 0,
            debug: false,
            pic: false,
            lto: false,
            build_kind: BridgeBuildKind::CheckOnly,
            link_dirs: &[],
            link_libs: &[],
            sanitizers: &[],
            snapshot_id: &ws.snapshot.id,
            dep_interfaces: &deps,
            shared_state: None,
            is_mixed: false,
            limits: DiagnosticLimits::default(),
        };
        bridge.compile_bridge(&ctx).source_digest
    };
    let d0 = digest_of(&p.0);
    p.write(
        "Cargo.toml",
        "[package]\nname = \"my-hyphen-app\"\nversion = \"0.1.1\"\nedition = \"2024\"\n",
    );
    let d1 = digest_of(&p.0);
    assert_ne!(d0, d1, "Cargo.toml change must invalidate source_digest");
    p.write(
        "build.rs",
        "fn main() { println!(\"cargo:rerun-if-changed=Cargo.toml\"); }\n",
    );
    let d2 = digest_of(&p.0);
    assert_ne!(d1, d2, "build.rs change must invalidate source_digest");
    let lock_body = "# This file is automatically @generated by Cargo.\nversion = 4\n\n[[package]]\nname = \"my-hyphen-app\"\nversion = \"0.1.1\"\n";
    p.write("Cargo.lock", lock_body);
    let d3 = digest_of(&p.0);
    assert_ne!(d2, d3, "Cargo.lock change must invalidate source_digest");

    // Existing Cargo.lock must remain byte-for-byte unchanged under --locked.
    let chk2 = run_cli(&p.0, &["check", "--root", "."]);
    assert_eq!(
        chk2.status.code(),
        Some(0),
        "check with Cargo.lock failed: {}",
        String::from_utf8_lossy(&chk2.stderr)
    );
    let after = fs::read_to_string(p.path("Cargo.lock")).expect("read Cargo.lock");
    assert_eq!(after, lock_body, "existing Cargo.lock must not be mutated");
}

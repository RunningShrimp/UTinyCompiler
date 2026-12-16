//! TEST-NATIVE-CC-ARG-01..04 (FEAT-F-02, user-approved 2026-12-16): the
//! repeatable `--cc-arg FLAG` passthrough to the downstream compiler for
//! `utiny build --target native` (`SPEC-NATIVE-001` §3 CLI contract,
//! AC-NATIVE-07 semantics, AC-NATIVE-08 cache keys, AC-NATIVE-10 red line).
//!
//! Strict TDD (AGENTS.md R2): must FAIL before the `--cc-arg` wiring and PASS
//! after. Covers:
//! - 01: CLI matrix — `check` refuses `--cc-arg`; `build --target native`
//!   accepts repeated `--cc-arg` flags (space and `=` forms) and reports them
//!   in the identity report; `--cc-arg` without `--target native`, or with
//!   `--emit utir|llvm-ir|c11`, is a usage error (exit 2), never a silent
//!   drop.
//! - 02: passthrough effect — an unknown flag reaches the downstream compiler
//!   and fails the build with `E-NATIVE-TOOLCHAIN-FAILED` naming the flag.
//! - 03: driver-level command construction lives in
//!   `crates/utiny-backend/src/driver/compile.rs` and `runtime_compile.rs`.
//! - 04: cache keys — different `--cc-arg` sets (and different orders) never
//!   reuse each other's runtime `.o`; the identical set in the same order
//!   hits the cache. (Per-module `.o` keys: TEST-NATIVE-CC-ARG-04b in
//!   `tests/native_m3e_modular_obj_cache.rs`.)
//!
//! `--cc-arg` is compile-only by design: it must never reach a link command
//! (link argument passthrough is out of scope for FEAT-F-02).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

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
            (Ok(bm), Ok(em)) => match (bm.modified().ok(), em.modified().ok()) {
                (Some(b), Some(e)) => b < e,
                _ => true,
            },
            _ => true,
        };
        if needs_build {
            let status = std::process::Command::new("cargo")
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
    std::process::Command::new(utiny_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn utiny")
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-native-cc-arg-{tag}-{}-{}",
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
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_c_project(p: &TempProject) {
    p.write("main.c", "int main(void) { return 42; }\n");
    p.write(
        "project.json",
        "{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":true}",
    );
}

fn write_go_hello(p: &TempProject) {
    p.write("go.mod", "module example.com/ccarg\ngo 1.22\n");
    p.write(
        "main.go",
        r#"package main

import "fmt"

func main() {
	fmt.Println("cc-arg")
}
"#,
    );
}

/// One native CLI build over the temp project with the given extra flags.
fn native_build(p: &TempProject, extra: &[&str]) -> Output {
    let mut args: Vec<&str> = vec![
        "build",
        "--root",
        ".",
        "--target",
        "native",
        "--cache-dir",
        "cache",
        "--cc",
        "/usr/bin/clang",
        "--out",
        "app.bin",
    ];
    args.extend_from_slice(extra);
    run_cli(&p.0, &args)
}

// TEST-NATIVE-CC-ARG-01a: `check` never accepts `--cc-arg` — it stays on the
// pre-existing usage-error path (`unknown argument`, exit 2).
#[test]
fn test_native_cc_arg_01a_check_rejects_cc_arg() {
    let p = TempProject::new("01a");
    write_c_project(&p);
    let out = run_cli(
        &p.0,
        &[
            "check",
            "--manifest",
            "project.json",
            "--cc-arg",
            "-DPROBE=1",
        ],
    );
    assert_eq!(
        out.status.code(),
        Some(2),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("unknown argument: --cc-arg"), "{stderr}");
}

// TEST-NATIVE-CC-ARG-01b: repeated `--cc-arg` (space and `=` forms) is
// accepted by `build --target native` and reported in the identity report.
#[test]
fn test_native_cc_arg_01b_build_native_accepts_and_reports_cc_args() {
    let p = TempProject::new("01b");
    write_c_project(&p);
    let out = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--cc",
            "/usr/bin/clang",
            "--cc-arg",
            "-DPROBE_X=1",
            "--cc-arg=-DPROBE_Y=2",
            "--out",
            "app.bin",
        ],
    );
    assert!(
        out.status.success(),
        "build with --cc-arg failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        stdout.contains("cc_args: 2"),
        "identity report must count cc args: {stdout}"
    );
    assert!(stdout.contains("cc_arg[0]: -DPROBE_X=1"), "{stdout}");
    assert!(stdout.contains("cc_arg[1]: -DPROBE_Y=2"), "{stdout}");
}

// TEST-NATIVE-CC-ARG-01c: `--cc-arg` is a usage error (exit 2) without
// `--target native` and with emits that never invoke the downstream compiler
// (`utir` / `llvm-ir` / `c11`) — never a silent drop.
#[test]
fn test_native_cc_arg_01c_cc_arg_rejected_off_native_or_offline_emits() {
    let p = TempProject::new("01c");
    write_c_project(&p);
    let cases: [(&[&str], &str); 4] = [
        (
            &[
                "build",
                "--manifest",
                "project.json",
                "--cc-arg",
                "-DPROBE=1",
                "--out",
                "a.utir",
            ],
            "--cc-arg requires --target native",
        ),
        (
            &[
                "build",
                "--manifest",
                "project.json",
                "--target",
                "native",
                "--emit",
                "utir",
                "--cc-arg",
                "-DPROBE=1",
                "--out",
                "b.utir",
            ],
            "--cc-arg is not valid with --emit utir",
        ),
        (
            &[
                "build",
                "--manifest",
                "project.json",
                "--target",
                "native",
                "--emit",
                "llvm-ir",
                "--cc-arg",
                "-DPROBE=1",
                "--out",
                "c.ll",
            ],
            "--cc-arg is not valid with --emit llvm-ir",
        ),
        (
            &[
                "build",
                "--manifest",
                "project.json",
                "--target",
                "native",
                "--emit",
                "c11",
                "--cc-arg",
                "-DPROBE=1",
                "--out",
                "d.c",
            ],
            "--cc-arg is not valid with --emit c11",
        ),
    ];
    for (args, message) in cases {
        let out = run_cli(&p.0, args);
        assert_eq!(
            out.status.code(),
            Some(2),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(message), "{args:?}: {stderr}");
    }
}

// TEST-NATIVE-CC-ARG-02: an unknown `--cc-arg` flag reaches the downstream
// compiler; the build fails with `E-NATIVE-TOOLCHAIN-FAILED` and the stderr
// clip names the flag (the `=` form also carries `--`-leading values, which
// the space form reserves for the value grammar).
#[test]
fn test_native_cc_arg_02_unknown_flag_reaches_downstream_compiler() {
    let p = TempProject::new("02");
    write_c_project(&p);
    let out = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--target",
            "native",
            "--cc",
            "/usr/bin/clang",
            "--cc-arg=-futiny-f02-no-such-flag",
            "--out",
            "app.bin",
        ],
    );
    assert!(
        !out.status.success(),
        "an unknown cc flag must fail the build"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("E-NATIVE-TOOLCHAIN-FAILED"), "{stderr}");
    assert!(
        stderr.contains("-futiny-f02-no-such-flag"),
        "stderr must name the failing flag: {stderr}"
    );
}

// TEST-NATIVE-CC-ARG-04a: the on-demand runtime archive cache keys partition
// on the `--cc-arg` set (and on the order within the set); the identical set
// in the same order hits the cache again instead of recompiling.
#[test]
fn test_native_cc_arg_04a_runtime_cache_keys_partition_cc_args() {
    let p = TempProject::new("04a");
    write_go_hello(&p);
    let rt_obj_names = || -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(p.0.join("cache").join("v4").join("rt"))
            .expect("runtime cache dir must exist after a native build")
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().is_some_and(|x| x == "o"))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };

    // Build A: first cc-arg set compiles the runtime objects under its key.
    let a = native_build(&p, &["--cc-arg", "-DPROBE_A=1"]);
    assert!(
        a.status.success(),
        "build A failed: {}",
        String::from_utf8_lossy(&a.stderr)
    );
    let set_a = rt_obj_names();
    assert!(
        !set_a.is_empty(),
        "a fmt-using Go build must compile runtime archives"
    );

    // Build B: a different set must compile fresh objects, not reuse A's.
    let b = native_build(&p, &["--cc-arg", "-DPROBE_B=1"]);
    assert!(
        b.status.success(),
        "build B failed: {}",
        String::from_utf8_lossy(&b.stderr)
    );
    let set_b = rt_obj_names();
    assert_eq!(
        set_b.len(),
        set_a.len() * 2,
        "a different --cc-arg set must compile new runtime objects instead of \
         reusing A's: A={set_a:?} B={set_b:?}"
    );

    // Build A again: the identical set hits the cache (no new objects).
    let a_again = native_build(&p, &["--cc-arg", "-DPROBE_A=1"]);
    assert!(
        a_again.status.success(),
        "build A again failed: {}",
        String::from_utf8_lossy(&a_again.stderr)
    );
    let set_a_again = rt_obj_names();
    assert_eq!(
        set_a_again, set_b,
        "the identical --cc-arg set must hit the cache without adding objects"
    );

    // Build SWAP: the same args in a different order are a different key.
    let swapped = native_build(&p, &["--cc-arg", "-DPROBE_B=1", "--cc-arg", "-DPROBE_A=1"]);
    assert!(
        swapped.status.success(),
        "build SWAP failed: {}",
        String::from_utf8_lossy(&swapped.stderr)
    );
    let set_swapped = rt_obj_names();
    assert_eq!(
        set_swapped.len(),
        set_a_again.len() + set_a.len(),
        "the same args in a different order must be a different cache key: \
         {set_swapped:?}"
    );
}

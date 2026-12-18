//! W5-S (2026-12-19): the native channel (`--target native --backend
//! c11-emit --emit obj`, clang-linked) silently produced WRONG string
//! literal data while the VM channel ran the same LIR correctly:
//! file-scope (incl. `static`) pointer and pointer-array globals
//! initialized from string literals ended up NULL / self-stored (rc=1 trap
//! or segfault), and block-scope pointer arrays copied their element
//! pointers into the wrong buffer. Referee: clang 21.1.8 `-std=gnu11 -O0`
//! x86_64, values measured 2026-12-19 (orchestrator probes cc6g..cc6i).
//! TEST-C-NATIVE-STR-01/02/03/12 pin the r7 concat-length behavior as
//! regression anchors under a FRESH cache dir (the orchestrator's "const
//! array takes the first literal" observation was a stale-incremental-cache
//! artifact, re-measured 2026-12-19: with a fresh `--cache-dir` the const
//! block array is 6 on both channels; not a W5-S defect).
//!
//! TEST-C-NATIVE-STR-01 — block const concat array: sizeof == 6 (anchor).
//! TEST-C-NATIVE-STR-02 — non-const concat array: 6 (anchor).
//! TEST-C-NATIVE-STR-03 — static local concat array: sizeof == 16 (anchor).
//! TEST-C-NATIVE-STR-04 — file-scope static pointer to literal: p[0] == 97.
//! TEST-C-NATIVE-STR-05 — file-scope const pointer to literal: p[0] == 97.
//! TEST-C-NATIVE-STR-06 — file-scope static pointer array: names[1][0] == 98.
//! TEST-C-NATIVE-STR-07 — static pointer to CONCAT literal: p[3] == 100.
//! TEST-C-NATIVE-STR-08 — static pointer array elem 0 data: t[0][3] == 100.
//! TEST-C-NATIVE-STR-09 — block pointer array with concat literal: t[0][3] == 100.
//! TEST-C-NATIVE-STR-10 — block single pointer regression anchor: p[0] == 97.
//! TEST-C-NATIVE-STR-11 — file-scope char array regression anchor: buf[0] == 97.
//! TEST-C-NATIVE-STR-12 — concat DATA byte: s[4] == 101 ('e', anchor).
//! TEST-C-NATIVE-STR-13 — two file-scope pointers to DIFFERENT literals keep
//!     distinct bindings (a wrong fix that rebinds a pointer to another
//!     same-shape literal would still pass 04..09 by value).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

fn utiny_bin() -> &'static Path {
    static BIN: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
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
        profile_dir.join(bin_name)
    })
}

fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(utiny_bin())
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn utiny")
}

static SEQ: AtomicU64 = AtomicU64::new(0);

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("utiny-w5s-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp project dir");
        TempProject(dir)
    }

    fn write(&self, name: &str, content: &str) {
        let path = self.0.join(name);
        fs::write(&path, content).expect("write file");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const MANIFEST: &str = r#"{"language_profile":"c11-native/0.5","target":"utiny-vm64-v2","files":["main.c"],"stdlib":false}"#;

/// Native channel: utiny emits an object with a FRESH cache dir, clang
/// links it, the process exit code is the observable. Also compiles the
/// same source with the referee clang directly and asserts the same exit
/// code (differential pin).
fn expect_native_and_clang(p: &TempProject, src: &str, expected: i32, tag: &str) {
    p.write("main.c", src);
    p.write("project.json", MANIFEST);
    let _ = fs::remove_dir_all(p.0.join("cache-native"));
    let out = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--cache-dir",
            "cache-native",
            "--target",
            "native",
            "--target-triple",
            "x86_64-unknown-linux-gnu",
            "--backend",
            "c11-emit",
            "--emit",
            "obj",
            "--cc-arg",
            "-O0",
            "--out",
            "w5s.o",
        ],
    );
    assert!(
        out.status.success(),
        "[{tag}] native build failed: {}{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    let link = Command::new("clang")
        .current_dir(&p.0)
        .args(["-o", "w5s_prog", "w5s.o"])
        .output()
        .expect("spawn clang link");
    assert!(
        link.status.success(),
        "[{tag}] clang link failed: {}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(p.0.join("w5s_prog"))
        .current_dir(&p.0)
        .output()
        .expect("spawn native binary");
    let rc = run.status.code().expect("native binary exit code");
    assert_eq!(
        rc, expected,
        "[{tag}] native rc {rc} != clang value {expected}"
    );
    let cref = Command::new("clang")
        .current_dir(&p.0)
        .args(["-std=gnu11", "-O0", "-o", "w5s_ref", "main.c"])
        .output()
        .expect("spawn clang referee compile");
    assert!(
        cref.status.success(),
        "[{tag}] referee clang compile failed: {}",
        String::from_utf8_lossy(&cref.stderr)
    );
    let crun = Command::new(p.0.join("w5s_ref"))
        .current_dir(&p.0)
        .output()
        .expect("spawn referee binary");
    let crc = crun.status.code().expect("referee exit code");
    assert_eq!(
        crc, expected,
        "[{tag}] referee clang rc {crc} != pinned {expected}"
    );
}

/// VM channel: build .utir with a FRESH cache dir, run, parse
/// `language_result: N`.
fn expect_vm(p: &TempProject, src: &str, expected: i64, tag: &str) {
    p.write("main.c", src);
    p.write("project.json", MANIFEST);
    let _ = fs::remove_dir_all(p.0.join("cache-vm"));
    let build = run_cli(
        &p.0,
        &[
            "build",
            "--manifest",
            "project.json",
            "--cache-dir",
            "cache-vm",
            "--out",
            "w5s.utir",
        ],
    );
    assert!(
        build.status.success(),
        "[{tag}] VM build failed: {}{}",
        String::from_utf8_lossy(&build.stderr),
        String::from_utf8_lossy(&build.stdout)
    );
    let run = run_cli(&p.0, &["run", "--artifact", "w5s.utir"]);
    assert!(
        run.status.success(),
        "[{tag}] VM run failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout).into_owned();
    let value: i64 = stdout
        .lines()
        .find_map(|l| l.strip_prefix("language_result: "))
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or_else(|| panic!("[{tag}] no language_result line in: {stdout}"));
    assert_eq!(value, expected, "[{tag}] VM value {value} != {expected}");
}

fn both_channels(tag: &str, src: &str, expected: i64) {
    let p = TempProject::new(tag);
    expect_vm(&p, src, expected, tag);
    let p2 = TempProject::new(tag);
    expect_native_and_clang(&p2, src, expected as i32, tag);
}

/// TEST-C-NATIVE-STR-01 (r7 anchor, fresh cache)
#[test]
fn str01_block_const_concat_array_sizeof() {
    both_channels(
        "str01",
        r#"int main(void) { const char s[] = "ab" "cde"; return sizeof(s); }
"#,
        6,
    );
}

/// TEST-C-NATIVE-STR-02 (r7 anchor: non-const)
#[test]
fn str02_block_concat_array_sizeof() {
    both_channels(
        "str02",
        r#"int main(void) { char s[] = "ab" "cde"; return (int)sizeof(s); }
"#,
        6,
    );
}

/// TEST-C-NATIVE-STR-03 (r7 anchor: static local concat array)
#[test]
fn str03_static_local_concat_array_sizeof() {
    both_channels(
        "str03",
        r#"int main(void) {
    static const char usage[] = "usage: x" " [opts]";
    return (int)sizeof(usage);
}
"#,
        16,
    );
}

/// TEST-C-NATIVE-STR-04
#[test]
fn str04_file_scope_static_ptr_literal() {
    both_channels(
        "str04",
        r#"static const char *p = "abcd";
int main(void) { return p[0]; }
"#,
        97,
    );
}

/// TEST-C-NATIVE-STR-05
#[test]
fn str05_file_scope_const_ptr_literal() {
    both_channels(
        "str05",
        r#"const char *p = "abcd";
int main(void) { return p[0]; }
"#,
        97,
    );
}

/// TEST-C-NATIVE-STR-06
#[test]
fn str06_file_scope_static_ptr_array() {
    both_channels(
        "str06",
        r#"static const char *names[] = { "a", "b" };
int main(void) { return names[1][0]; }
"#,
        98,
    );
}

/// TEST-C-NATIVE-STR-07 (concat data through a pointer)
#[test]
fn str07_static_ptr_concat_literal() {
    both_channels(
        "str07",
        r#"static const char *p = "ab" "cd";
int main(void) { return p[3]; }
"#,
        100,
    );
}

/// TEST-C-NATIVE-STR-08
#[test]
fn str08_static_ptr_array_elem0_data() {
    both_channels(
        "str08",
        r#"static const char *t[] = { "abcd", "e" };
int main(void) { return t[0][3]; }
"#,
        100,
    );
}

/// TEST-C-NATIVE-STR-09
#[test]
fn str09_block_ptr_array_concat_literal() {
    both_channels(
        "str09",
        r#"int main(void) { const char *t[] = { "ab" "cd", "e" }; return t[0][3]; }
"#,
        100,
    );
}

/// TEST-C-NATIVE-STR-10 (regression anchor: block single pointer)
#[test]
fn str10_block_ptr_literal() {
    both_channels(
        "str10",
        r#"int main(void) { const char *p = "abcd"; return p[0]; }
"#,
        97,
    );
}

/// TEST-C-NATIVE-STR-11 (regression anchor: file-scope char array)
#[test]
fn str11_file_scope_char_array() {
    both_channels(
        "str11",
        r#"static const char buf[] = "abcd";
int main(void) { return buf[0]; }
"#,
        97,
    );
}

/// TEST-C-NATIVE-STR-12 (r7 anchor: 'e' of "cde" survives)
#[test]
fn str12_concat_data_last_byte() {
    both_channels(
        "str12",
        r#"int main(void) { const char s[] = "ab" "cde"; return s[4]; }
"#,
        101,
    );
}

/// TEST-C-NATIVE-STR-13 (distinct bindings: a[1]='y'=121, b[1]='w'=119,
/// clang-measured rc 60; rebinding `b` to `a`'s literal would give 62)
#[test]
fn str13_two_file_scope_ptrs_distinct_literals() {
    both_channels(
        "str13",
        r#"static const char *a = "xy";
static const char *b = "zw";
int main(void) { return a[1] + b[1] - 180; }
"#,
        60,
    );
}

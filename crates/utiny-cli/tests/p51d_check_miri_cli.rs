//! P5.1d CLI contract: "utiny check --miri" (ADR-018 Phase 5 pillar 2).
//!
//! - check --miri rejects temporal UB programs (E-UB-USE-AFTER-FREE, exit 1)
//! - plain check accepts the same program (exit 0)
//! - --explain documents all UB codes
//! - duplicate --miri flags are a usage error (exit 2)

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-p51d-cli-{}-{}-{}",
            tag,
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        fs::create_dir_all(path.join("src")).expect("create src dir");
        fs::create_dir_all(path.join("include")).expect("create include dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("write");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const DECLS: &str = "int *malloc(unsigned long size);\nvoid free(void *ptr);\n";

const UAF_MAIN: &str =
    "int main(void) {\n    int *p = malloc(8);\n    free(p);\n    return *p;\n}\n";

// The Miri oracle identifies heap sites by imported symbol name (see
// utiny-ir/src/v2/verify/ub_lifetime/sites.rs), so the provider only needs
// linkable definitions of malloc/free. The R2-01 gate rejects mutable
// file-scope globals, so the backing store is a const pool.
const LIBC_PROVIDER: &str = "static const int pool[16];\nint *malloc(unsigned long size) {\n    (void)size;\n    return (int *)pool;\n}\nvoid free(void *ptr) {\n}\n";

fn write_uaf_project(dir: &TempDir) -> PathBuf {
    let mut source = String::from(DECLS);
    source.push_str(UAF_MAIN);
    dir.write("src/main.c", &source);
    dir.write("src/libc.c", LIBC_PROVIDER);
    let manifest = "{\"schema_version\":2,\"abi\":\"utiny.abi.v1\",\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"entry_module\":\"main\",\"include_dirs\":[\"include\"],\"stdlib\":false,\"modules\":[{\"id\":\"main\",\"language_profile\":\"c11/0.3\",\"files\":[\"src/main.c\"]},{\"id\":\"libc\",\"language_profile\":\"c11/0.3\",\"files\":[\"src/libc.c\"]}]}";
    dir.write("project.json", manifest);
    dir.0.join("project.json")
}

fn check(bin: &str, manifest: &Path, miri: bool) -> (Option<i32>, String, String) {
    let mut args = vec!["check".to_string(), "--manifest".to_string()];
    args.push(manifest.to_string_lossy().into_owned());
    if miri {
        args.push("--miri".to_string());
    }
    let r = Command::new(bin)
        .args(&args)
        .output()
        .expect("run cli check");
    (
        r.status.code(),
        String::from_utf8_lossy(&r.stdout).into_owned(),
        String::from_utf8_lossy(&r.stderr).into_owned(),
    )
}

fn utiny_bin() -> String {
    env!("CARGO_BIN_EXE_utiny").to_string()
}

#[test]
fn t01_check_miri_rejects_use_after_free_with_exit_1() {
    let bin = utiny_bin();
    let dir = TempDir::new("uaf");
    let manifest = write_uaf_project(&dir);
    let (code, stdout, stderr) = check(&bin, &manifest, true);
    let all = format!("{stdout}{stderr}");
    assert_eq!(code, Some(1), "check --miri must exit 1 on UB: {all}");
    assert!(all.contains("E-UB-USE-AFTER-FREE"), "missing code: {all}");
}

#[test]
fn t02_plain_check_accepts_the_same_program() {
    let bin = utiny_bin();
    let dir = TempDir::new("plain");
    let manifest = write_uaf_project(&dir);
    let (code, stdout, stderr) = check(&bin, &manifest, false);
    let all = format!("{stdout}{stderr}");
    assert_eq!(code, Some(0), "plain check must accept the program: {all}");
    assert!(
        stdout.contains("snapshot_id"),
        "missing snapshot id: {stdout}"
    );
    assert!(
        !all.contains("E-UB-"),
        "plain check must not emit UB codes: {all}"
    );
}

#[test]
fn t03_explain_documents_all_ub_codes() {
    let bin = utiny_bin();
    for code in [
        "E-UB-USE-AFTER-FREE",
        "E-UB-DOUBLE-FREE",
        "E-UB-UNINITIALIZED-READ",
    ] {
        let r = Command::new(&bin)
            .args(["--explain", code])
            .output()
            .expect("run cli explain");
        let text = String::from_utf8_lossy(&r.stdout).into_owned();
        assert_eq!(r.status.code(), Some(0), "explain {code} must succeed");
        assert!(!text.is_empty(), "explain {code} must print the rule");
    }
}

#[test]
fn t04_duplicate_miri_flag_is_a_usage_error() {
    let bin = utiny_bin();
    let dir = TempDir::new("dup");
    let manifest = write_uaf_project(&dir);
    let mut args = vec!["check".to_string(), "--manifest".to_string()];
    args.push(manifest.to_string_lossy().into_owned());
    args.push("--miri".to_string());
    args.push("--miri".to_string());
    let r = Command::new(&bin)
        .args(&args)
        .output()
        .expect("run cli check");
    assert_eq!(r.status.code(), Some(2), "duplicate --miri must exit 2");
    let stderr = String::from_utf8_lossy(&r.stderr).into_owned();
    assert!(
        stderr.contains("--miri"),
        "usage error must name the flag: {stderr}"
    );
}

const LEAK_MAIN: &str = "int main(void) {\n    int *p = malloc(8);\n    return 0;\n}\n";

const ESCAPE_MAIN: &str = "int *get(void) {\n    int *p = malloc(8);\n    return p;\n}\nint main(void) {\n    int *q = get();\n    free(q);\n    return 0;\n}\n";

fn write_leak_project(dir: &TempDir, body: &str, tag: &str) -> PathBuf {
    let _ = tag;
    let mut source = String::from(DECLS);
    source.push_str(body);
    dir.write("src/main.c", &source);
    dir.write("src/libc.c", LIBC_PROVIDER);
    let manifest = "{\"schema_version\":2,\"abi\":\"utiny.abi.v1\",\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"entry_module\":\"main\",\"include_dirs\":[\"include\"],\"stdlib\":false,\"modules\":[{\"id\":\"main\",\"language_profile\":\"c11/0.3\",\"files\":[\"src/main.c\"]},{\"id\":\"libc\",\"language_profile\":\"c11/0.3\",\"files\":[\"src/libc.c\"]}]}";
    dir.write("project.json", manifest);
    dir.0.join("project.json")
}

#[test]
fn t05_check_miri_rejects_leaked_allocation_with_exit_1() {
    let bin = utiny_bin();
    let dir = TempDir::new("leak");
    let manifest = write_leak_project(&dir, LEAK_MAIN, "leak");
    let (code, stdout, stderr) = check(&bin, &manifest, true);
    let all = format!("{stdout}{stderr}");
    assert_eq!(code, Some(1), "check --miri must exit 1 on a leak: {all}");
    assert!(all.contains("E-UB-LEAK"), "missing code: {all}");
}

#[test]
fn t06_check_miri_accepts_escaped_allocation() {
    let bin = utiny_bin();
    let dir = TempDir::new("escape-cli");
    let manifest = write_leak_project(&dir, ESCAPE_MAIN, "escape");
    let (code, stdout, stderr) = check(&bin, &manifest, true);
    let all = format!("{stdout}{stderr}");
    assert_eq!(
        code,
        Some(0),
        "an allocation returned to the caller is not a leak: {all}"
    );
    assert!(!all.contains("E-UB-LEAK"), "unexpected leak code: {all}");
}

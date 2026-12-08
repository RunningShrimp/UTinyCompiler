//! P5.1a CLI contract: "utiny run --miri" (ADR-018 Phase 5).
//!
//! - miri mode classifies UB traps (E-MIRI-UB, exit 1)
//! - miri mode rejects IR v1 artifacts (E-MIRI-UNSUPPORTED, exit 2)
//! - miri mode runs clean programs like plain run

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-p51a-cli-{}-{}-{}",
            tag,
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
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

fn v2_manifest(modules: &str) -> String {
    let mut s = String::new();
    s.push_str("{\"schema_version\":2,\"abi\":\"utiny.abi.v1\",\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"entry_module\":\"main\",\"include_dirs\":[\"include\"],\"stdlib\":false,\"modules\":");
    s.push_str(modules);
    s.push('}');
    s
}

fn build(bin: &str, dir: &TempDir, manifest: &str, out: &str) {
    dir.write("project.json", manifest);
    let artifact = dir.0.join(out);
    let b = Command::new(bin)
        .args(["build", "--manifest"])
        .arg(dir.0.join("project.json"))
        .arg("--out")
        .arg(&artifact)
        .output()
        .expect("run cli build");
    assert!(
        b.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&b.stderr)
    );
}

fn run(bin: &str, artifact: &Path, miri: bool) -> (Option<i32>, String, String) {
    let mut args = vec!["run".to_string(), "--artifact".to_string()];
    args.push(artifact.to_string_lossy().into_owned());
    if miri {
        args.push("--miri".to_string());
    }
    let r = Command::new(bin).args(&args).output().expect("run cli run");
    (
        r.status.code(),
        String::from_utf8_lossy(&r.stdout).into_owned(),
        String::from_utf8_lossy(&r.stderr).into_owned(),
    )
}

const OVERFLOW_LIB: &str = "int add_ints(int a, int b) {\n    return a + b;\n}\n";
const OVERFLOW_MAIN: &str =
    "int add_ints(int a, int b);\n\nint main(void) {\n    return add_ints(2147483647, 1);\n}\n";
const CLEAN_MAIN: &str = "int main(void) {\n    return 7;\n}\n";

#[test]
fn test_p51a_cli_miri_flags_signed_overflow_as_ub() {
    let bin = env!("CARGO_BIN_EXE_utiny");
    let dir = TempDir::new("overflow");
    dir.write("lib.c", OVERFLOW_LIB);
    dir.write("main.c", OVERFLOW_MAIN);
    let manifest = v2_manifest(
        "[{\"id\":\"lib\",\"language_profile\":\"c11/0.3\",\"files\":[\"lib.c\"]},{\"id\":\"main\",\"language_profile\":\"c11/0.3\",\"files\":[\"main.c\"]}]",
    );
    build(bin, &dir, &manifest, "overflow.utir");
    let (code, stdout, stderr) = run(bin, &dir.0.join("overflow.utir"), true);
    assert_eq!(
        code,
        Some(1),
        "miri UB must exit 1, stdout: {stdout}, stderr: {stderr}"
    );
    let combined = format!("{stdout}{stderr}");
    assert!(
        combined.contains("E-MIRI-UB"),
        "missing E-MIRI-UB: {combined}"
    );
    assert!(
        combined.contains("E-VM-OVERFLOW"),
        "missing underlying trap: {combined}"
    );
}

#[test]
fn test_p51a_cli_miri_rejects_ir_v1_artifacts() {
    let bin = env!("CARGO_BIN_EXE_utiny");
    let dir = TempDir::new("v1");
    dir.write("main.c0", "int main(void) { return 7; }\n");
    let manifest = "{\"language_profile\":\"c0-safe/0.1\",\"target\":\"utiny-vm32-v1\",\"files\":[\"main.c0\"]}";
    build(bin, &dir, manifest, "v1.utir");
    let (code, stdout, stderr) = run(bin, &dir.0.join("v1.utir"), true);
    assert_eq!(
        code,
        Some(2),
        "miri on IR v1 must exit 2, stdout: {stdout}, stderr: {stderr}"
    );
    let combined = format!("{stdout}{stderr}");
    assert!(
        combined.contains("E-MIRI-UNSUPPORTED"),
        "missing code: {combined}"
    );
}

#[test]
fn test_p51a_cli_miri_runs_clean_program() {
    let bin = env!("CARGO_BIN_EXE_utiny");
    let dir = TempDir::new("clean");
    dir.write("main.c", CLEAN_MAIN);
    let manifest =
        v2_manifest("[{\"id\":\"main\",\"language_profile\":\"c11/0.3\",\"files\":[\"main.c\"]}]");
    build(bin, &dir, &manifest, "clean.utir");
    let (code, stdout, stderr) = run(bin, &dir.0.join("clean.utir"), true);
    assert!(
        code == Some(0),
        "clean miri run must exit 0, stderr: {stderr}"
    );
    assert!(stdout.contains("language_result: 7"), "stdout: {stdout}");
}

//! P5.1b CLI contract: "utiny run --explore-concurrency" (ADR-018 Phase 5).
//!
//! - exploration reports a schedule-dependent deadlock as a replayable trace
//! - --explore-max-schedules caps the schedule budget
//! - IR v1 artifacts are rejected with E-EXPL-UNSUPPORTED (exit 2)
//! - clean programs explore exactly one schedule
//! - --miri and --explore-concurrency are mutually exclusive (usage error)

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-p51b-cli-{}-{}-{}",
            tag,
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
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

const DEADLOCK_MAIN: &str = "package main\n\nfunc w2(a chan int, c chan int) {\n    a <- 2\n    c <- 3\n}\n\nfunc w1(a chan int) {\n    a <- 1\n}\n\nfunc main() {\n    a := make(chan int)\n    c := make(chan int)\n    go w2(a, c)\n    go w1(a)\n    v := <-a\n    x := <-c\n    y := <-a\n    _ = v\n    _ = x\n    _ = y\n}\n";
const CLEAN_MAIN: &str = "package main\n\nfunc main() {\n    v := 7\n    _ = v\n}\n";

fn write_go_project(dir: &TempDir, source: &str) {
    dir.write("go.mod", "module p51bcli\n\ngo 1.21\n");
    dir.write("main.go", source);
}

fn build_root(bin: &str, dir: &TempDir, out: &str) {
    let artifact = dir.0.join(out);
    let b = Command::new(bin)
        .args(["build", "--root"])
        .arg(&dir.0)
        .arg("--out")
        .arg(&artifact)
        .output()
        .expect("run cli build");
    assert!(
        b.status.success(),
        "go build failed: {}",
        String::from_utf8_lossy(&b.stderr)
    );
}

fn run(bin: &str, artifact: &Path, extra: &[&str]) -> (Option<i32>, String, String) {
    let mut args = vec!["run".to_string(), "--artifact".to_string()];
    args.push(artifact.to_string_lossy().into_owned());
    for arg in extra {
        args.push((*arg).to_string());
    }
    let r = Command::new(bin).args(&args).output().expect("run cli run");
    (
        r.status.code(),
        String::from_utf8_lossy(&r.stdout).into_owned(),
        String::from_utf8_lossy(&r.stderr).into_owned(),
    )
}

#[test]
fn test_p51b_cli_explore_finds_schedule_dependent_deadlock() {
    let bin = env!("CARGO_BIN_EXE_utiny");
    let dir = TempDir::new("deadlock");
    write_go_project(&dir, DEADLOCK_MAIN);
    build_root(bin, &dir, "deadlock.utir");
    let (code, stdout, stderr) = run(
        bin,
        &dir.0.join("deadlock.utir"),
        &["--explore-concurrency"],
    );
    assert_eq!(
        code,
        Some(0),
        "explore reports via exit 0, stderr: {stderr}"
    );
    assert!(
        stdout.contains("explore_report: explored="),
        "stdout: {stdout}"
    );
    assert!(
        !stdout.contains("deadlocked=0"),
        "must find a deadlock: {stdout}"
    );
    assert!(
        stdout.contains("explore_deadlock[0]: decisions=["),
        "stdout: {stdout}"
    );
    assert!(
        stdout.contains(".go"),
        "blocked spans must point at main.go: {stdout}"
    );
}

#[test]
fn test_p51b_cli_explore_max_schedules_caps_budget() {
    let bin = env!("CARGO_BIN_EXE_utiny");
    let dir = TempDir::new("cap");
    write_go_project(&dir, DEADLOCK_MAIN);
    build_root(bin, &dir, "cap.utir");
    let (code, stdout, stderr) = run(
        bin,
        &dir.0.join("cap.utir"),
        &["--explore-concurrency", "--explore-max-schedules", "1"],
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert!(stdout.contains("explored=1"), "stdout: {stdout}");
    assert!(
        stdout.contains("deadlocked=0"),
        "only the default schedule ran: {stdout}"
    );
}

#[test]
fn test_p51b_cli_explore_rejects_ir_v1_artifacts() {
    let bin = env!("CARGO_BIN_EXE_utiny");
    let dir = TempDir::new("v1");
    dir.write("main.c0", "int main(void) { return 7; }\n");
    let manifest = "{\"language_profile\":\"c0-safe/0.1\",\"target\":\"utiny-vm32-v1\",\"files\":[\"main.c0\"]}";
    dir.write("project.json", manifest);
    let artifact = dir.0.join("v1.utir");
    let b = Command::new(bin)
        .args(["build", "--manifest"])
        .arg(dir.0.join("project.json"))
        .arg("--out")
        .arg(&artifact)
        .output()
        .expect("run cli build");
    assert!(
        b.status.success(),
        "v1 build failed: {}",
        String::from_utf8_lossy(&b.stderr)
    );
    let (code, stdout, stderr) = run(bin, &artifact, &["--explore-concurrency"]);
    assert_eq!(
        code,
        Some(2),
        "explore on IR v1 must exit 2, stderr: {stderr}"
    );
    let combined = format!("{stdout}{stderr}");
    assert!(
        combined.contains("E-EXPL-UNSUPPORTED"),
        "missing code: {combined}"
    );
}

#[test]
fn test_p51b_cli_explore_runs_clean_program_single_schedule() {
    let bin = env!("CARGO_BIN_EXE_utiny");
    let dir = TempDir::new("clean");
    write_go_project(&dir, CLEAN_MAIN);
    build_root(bin, &dir, "clean.utir");
    let (code, stdout, stderr) = run(bin, &dir.0.join("clean.utir"), &["--explore-concurrency"]);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert!(
        stdout.contains("explored=1 completed=1 deadlocked=0 budget_exhausted=0 truncated=false"),
        "stdout: {stdout}"
    );
}

#[test]
fn test_p51b_cli_miri_and_explore_are_mutually_exclusive() {
    let bin = env!("CARGO_BIN_EXE_utiny");
    let dir = TempDir::new("mutex");
    write_go_project(&dir, CLEAN_MAIN);
    build_root(bin, &dir, "mutex.utir");
    let (code, _stdout, stderr) = run(
        bin,
        &dir.0.join("mutex.utir"),
        &["--miri", "--explore-concurrency"],
    );
    assert_eq!(
        code,
        Some(2),
        "mutually exclusive flags must exit 2, stderr: {stderr}"
    );
    assert!(
        stderr.contains("mutually exclusive"),
        "usage error must explain the conflict: {stderr}"
    );
}

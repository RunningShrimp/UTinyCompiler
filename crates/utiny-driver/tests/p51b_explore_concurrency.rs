//! P5.1b: bounded concurrency exploration oracle (ADR-018 Phase 5).
//!
//! Contract: "utiny run --explore-concurrency" replays alternative goroutine
//! schedules of an IR v2 artifact within a bounded budget, reports how many
//! schedules completed, deadlocked or exhausted the step budget, and lists
//! every deadlocking schedule as a replayable decision trace with blocked
//! spans. IR v1 artifacts are rejected with E-EXPL-UNSUPPORTED; plain runs
//! are untouched (the default deterministic schedule keeps its behavior).

use std::fs;
use std::path::PathBuf;
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_core::project::ProjectInput;
use utiny_driver::Session;
use utiny_driver::artifact_io::{
    CommandError, DEFAULT_MAX_FRAMES, RunLimits, run_any_explore, run_any_with_frame_limit,
};

static PROFILES: Once = Once::new();
static SEQ: AtomicU64 = AtomicU64::new(0);

fn ensure_profiles() {
    PROFILES.call_once(|| {
        let _ = utiny_frontends::registry::FrontendRegistry::builtin();
    });
}

struct TempProject {
    dir: PathBuf,
}

impl TempProject {
    fn new(tag: &str) -> Self {
        let seq = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("utiny-p51b-{}-{}-{}", tag, std::process::id(), seq));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self { dir }
    }

    fn write(&self, rel: &str, content: &str) {
        let path = self.dir.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(path, content).expect("write fixture file");
    }

    fn go_input(&self) -> ProjectInput {
        ProjectInput::from_go_mod_root(self.dir.clone()).expect("fixture go.mod must load")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn build_go_project(tag: &str, source: &str) -> (TempProject, PathBuf) {
    ensure_profiles();
    let project = TempProject::new(tag);
    project.write(
        "go.mod",
        "module p51b

go 1.21
",
    );
    project.write("main.go", source);
    let input = project.go_input();
    let artifact = project.dir.join("app.utir");
    Session::new()
        .build_project_artifact(&input, &artifact)
        .expect("fixture go build must succeed");
    (project, artifact)
}

fn build_v1_project(tag: &str) -> (TempProject, PathBuf) {
    ensure_profiles();
    let project = TempProject::new(tag);
    project.write(
        "main.c0",
        "int main(void) { return 7; }
",
    );
    let manifest = "{\"language_profile\":\"c0-safe/0.1\",\"target\":\"utiny-vm32-v1\",\"files\":[\"main.c0\"]}";
    let input = {
        let path = project.dir.join("project.json");
        fs::write(&path, manifest).expect("write manifest");
        ProjectInput::from_manifest_file(path).expect("fixture manifest must load")
    };
    let artifact = project.dir.join("app.utir");
    Session::new()
        .build_project_artifact(&input, &artifact)
        .expect("fixture v1 build must succeed");
    (project, artifact)
}

fn expect_invalid(error: CommandError) -> Box<utiny_core::diagnostic::Diagnostic> {
    match error {
        CommandError::Invalid(d) => d,
        CommandError::Failed(d) => panic!("expected Invalid, got Failed: {}", d.message),
    }
}

const HANDSHAKE_MAIN: &str = "package main\n\nfunc worker(done chan int) {\n    done <- 7\n}\n\nfunc main() {\n    done := make(chan int)\n    go worker(done)\n    v := <-done\n    _ = v\n}\n";

// two senders race for the first slot of channel a; the loser of that race
// stays blocked on its first send, so main's subsequent receive on channel c
// either completes (w2 won the race and delivers c) or deadlocks with every
// goroutine asleep (w1 won the race and w2 never reaches its c send).
const DEADLOCK_MAIN: &str = "package main\n\nfunc w2(a chan int, c chan int) {\n    a <- 2\n    c <- 3\n}\n\nfunc w1(a chan int) {\n    a <- 1\n}\n\nfunc main() {\n    a := make(chan int)\n    c := make(chan int)\n    go w2(a, c)\n    go w1(a)\n    v := <-a\n    x := <-c\n    y := <-a\n    _ = v\n    _ = x\n    _ = y\n}\n";

const CLEAN_MAIN: &str = "package main\n\nfunc main() {\n    v := 7\n    _ = v\n}\n";

#[test]
fn test_p51b_01_explore_reports_completion_for_deterministic_handshake() {
    let (_project, artifact) = build_go_project("handshake", HANDSHAKE_MAIN);
    let (identity, report) = run_any_explore(
        &artifact,
        None,
        None,
        RunLimits::default(),
        DEFAULT_MAX_FRAMES,
        Default::default(),
    )
    .expect("handshake program must explore cleanly");
    assert_eq!(identity.format, "utiny.ir.v2");
    assert!(
        report.schedules_explored >= 1,
        "at least the default schedule runs"
    );
    assert!(
        report.completed >= 1,
        "the deterministic schedule completes"
    );
    assert!(
        report.deadlocked.is_empty(),
        "handshake must not deadlock, got {:?}",
        report.deadlocked
    );
    assert!(!report.truncated, "tiny program must fit the bound");
}

#[test]
fn test_p51b_02_explore_finds_schedule_dependent_deadlock() {
    let (_project, artifact) = build_go_project("deadlock", DEADLOCK_MAIN);
    let (_identity, report) = run_any_explore(
        &artifact,
        None,
        None,
        RunLimits::default(),
        DEFAULT_MAX_FRAMES,
        Default::default(),
    )
    .expect("exploration must complete within bounds");
    assert!(report.completed >= 1, "the default schedule completes");
    assert!(
        report.schedules_explored >= 2,
        "exploration must try alternative schedules, explored {}",
        report.schedules_explored
    );
    assert!(
        !report.deadlocked.is_empty(),
        "exploration must find the consumer-first deadlock, report: {:?}",
        report
    );
    for trace in &report.deadlocked {
        assert!(
            !trace.decisions.is_empty(),
            "a deadlock trace must record schedule decisions"
        );
        assert!(
            !trace.blocked.is_empty(),
            "a deadlock trace must list blocked goroutine spans"
        );
        assert!(
            trace.blocked.iter().any(|s| s.file.ends_with(".go")),
            "blocked spans must point at fixture source, got {:?}",
            trace.blocked
        );
    }
}

#[test]
fn test_p51b_03_explore_single_schedule_without_goroutines() {
    let (_project, artifact) = build_go_project("clean", CLEAN_MAIN);
    let (_identity, report) = run_any_explore(
        &artifact,
        None,
        None,
        RunLimits::default(),
        DEFAULT_MAX_FRAMES,
        Default::default(),
    )
    .expect("clean program must explore");
    assert_eq!(report.schedules_explored, 1);
    assert_eq!(report.completed, 1);
    assert!(report.deadlocked.is_empty());
    assert_eq!(report.budget_exhausted, 0);
}

#[test]
fn test_p51b_04_plain_run_of_deadlock_fixture_still_completes() {
    let (_project, artifact) = build_go_project("plaindead", DEADLOCK_MAIN);
    let (_identity, output) = run_any_with_frame_limit(
        &artifact,
        None,
        None,
        RunLimits::default(),
        DEFAULT_MAX_FRAMES,
    )
    .expect("the default schedule must complete without exploration");
    match output {
        utiny_driver::artifact_io::RunOutput::V2(_) => {}
        other => panic!("expected IR v2 run output, got {:?}", other),
    }
}

#[test]
fn test_p51b_05_explore_rejects_ir_v1_artifacts() {
    let (_project, artifact) = build_v1_project("v1expl");
    let error = run_any_explore(
        &artifact,
        None,
        None,
        RunLimits::default(),
        DEFAULT_MAX_FRAMES,
        Default::default(),
    )
    .expect_err("exploration must reject IR v1 artifacts");
    let diag = expect_invalid(error);
    assert_eq!(diag.code, "E-EXPL-UNSUPPORTED");
}

#[test]
fn test_p51b_06_explain_rule_for_unsupported_code() {
    let session = Session::new();
    assert!(
        session.explain("E-EXPL-UNSUPPORTED", None).is_some(),
        "E-EXPL-UNSUPPORTED must have an explain rule"
    );
}

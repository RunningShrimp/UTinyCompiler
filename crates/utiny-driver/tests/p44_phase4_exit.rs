//! P4.4 acceptance: ADR-018 Phase 4 exit gate on a twelve-module workspace.
//!
//! ADR-018 section 5, Phase 4 acceptance wording: a large workspace where a
//! single private-body edit rebuilds measurably faster than the module-level
//! baseline, and the incremental result stays byte-equivalent to a full
//! --jobs 1 run. P4.2b wired the query facade into the session pipeline; this
//! file pins the exit evidence at scale.

use std::fs;
use std::path::PathBuf;
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use utiny_core::project::ProjectInput;
use utiny_driver::{CacheMode, Session};

static ONCE: Once = Once::new();

fn ensure_profiles() {
    ONCE.call_once(|| {
        let _ = utiny_frontends::registry::FrontendRegistry::builtin();
    });
}

const MODULE_COUNT: u32 = 40;

// Module m_k defines op_k and calls op_{k+1} through an extern declaration;
// the entry module calls op_1. Only m01 gets rewritten between runs, and the
// rewrite touches a static helper body only, so every exported signature and
// therefore every interface fingerprint outside m01 stays identical. Forty
// modules make the rebuild selectivity and timing gap decisive instead of
// noise-bound.
const HELPERS_PER_MODULE: u32 = 50;

// Each module carries fifty chained static helpers so its parse/check cost is
// real work; otherwise the fixed overhead of the query bookkeeping drowns the
// thirty-nine-module gap and the timing comparison becomes noise-bound.
fn module_src(k: u32) -> String {
    let mut src = String::new();
    if k != MODULE_COUNT - 1 {
        src.push_str(&format!("extern int op_{next}(void);\n\n", next = k + 1));
    }
    for h in 0..HELPERS_PER_MODULE {
        if h == 0 {
            src.push_str(&format!(
                "static int h_{k}_0(void) {{\n    return {k};\n}}\n\n"
            ));
        } else {
            src.push_str(&format!(
                "static int h_{k}_{h}(void) {{\n    return h_{k}_{prev}() + 1;\n}}\n\n",
                prev = h - 1
            ));
        }
    }
    let tail = HELPERS_PER_MODULE - 1;
    if k == MODULE_COUNT - 1 {
        src.push_str(&format!(
            "int op_{k}(void) {{\n    return h_{k}_{tail}();\n}}\n"
        ));
    } else {
        src.push_str(&format!(
            "int op_{k}(void) {{\n    return h_{k}_{tail}() + op_{next}();\n}}\n",
            next = k + 1
        ));
    }
    src
}

fn edited_module_src() -> String {
    "extern int op_2(void);\n\nstatic int adjust_1(void) {\n    return 100;\n}\n\nint op_1(void) {\n    return adjust_1() + op_2();\n}\n".to_string()
}

fn modules_json() -> String {
    let mut parts: Vec<String> = vec![
        "{\"id\":\"app\",\"language_profile\":\"c11/0.3\",\"files\":[\"src/m00.c\"]}".to_string(),
    ];
    for k in 1..MODULE_COUNT {
        parts.push(format!(
            "{{\"id\":\"m{k:02}\",\"language_profile\":\"c11/0.3\",\"files\":[\"src/m{k:02}.c\"]}}"
        ));
    }
    format!("[{}]", parts.join(","))
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "utiny-p44-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).expect("create src dir");
        let main_c = "extern int op_1(void);\n\nint main(void) {\n    return op_1() - 66;\n}\n";
        fs::write(root.join("src/m00.c"), main_c).expect("write m00.c");
        for k in 1..MODULE_COUNT {
            fs::write(root.join(format!("src/m{k:02}.c")), module_src(k))
                .expect("write module source");
        }
        let manifest = format!(
            "{{\"schema_version\":2,\"abi\":\"utiny.abi.v1\",\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"entry_module\":\"app\",\"stdlib\":false,\"modules\":{}}}",
            modules_json()
        );
        fs::write(root.join("project.json"), manifest).expect("write project.json");
        Self(root)
    }

    fn rewrite_module_01(&self) {
        fs::write(self.0.join("src/m01.c"), edited_module_src()).expect("rewrite m01.c");
    }

    fn input(&self) -> ProjectInput {
        ProjectInput::from_manifest_file(self.0.join("project.json")).expect("manifest must load")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stats_tuple(stats: utiny_driver::QueryStats) -> (u64, u64, u64) {
    (stats.computed, stats.reused, stats.stale)
}

fn delta(before: (u64, u64, u64), after: (u64, u64, u64)) -> (u64, u64, u64) {
    (after.0 - before.0, after.1 - before.1, after.2 - before.2)
}

#[test]
fn test_p44_01_private_edit_at_scale_recomputes_single_module() {
    ensure_profiles();
    let project = TempProject::new("01");
    let session = Session::new();
    let first = session.check(&project.input());
    assert!(
        first.ok,
        "baseline check must pass: {:?}",
        first.diagnostics
    );
    let before = stats_tuple(session.query_stats());
    project.rewrite_module_01();
    let second = session.check(&project.input());
    assert!(
        second.ok,
        "private-body edit must still pass: {:?}",
        second.diagnostics
    );
    let after = stats_tuple(session.query_stats());
    assert_eq!(
        delta(before, after),
        // P4.2c: the recomputed module publishes three layers
        // (Signature + Body + Hir) in one recompute.
        (3, 39, 1),
        "a single private-body edit must recompute exactly one of forty modules"
    );
}

#[test]
fn test_p44_02_incremental_build_matches_full_build_snapshot() {
    ensure_profiles();
    let project = TempProject::new("02");
    let session = Session::new();
    let baseline = session
        .build(&project.input())
        .expect("baseline build must pass");
    project.rewrite_module_01();
    let incremental = session
        .build(&project.input())
        .expect("incremental build must pass");
    let full = Session::new()
        .with_cache_mode(CacheMode::Full)
        .build(&project.input())
        .expect("full build must pass");
    assert_eq!(
        incremental.snapshot_id, full.snapshot_id,
        "an incremental build after a private-body edit must be snapshot-identical to a full run"
    );
    assert_eq!(
        incremental.artifact_format, full.artifact_format,
        "incremental and full builds must agree on the artifact format"
    );
    assert_eq!(
        incremental.sources, full.sources,
        "incremental and full builds must agree on the source map"
    );
    let _ = baseline;
}

#[test]
fn test_p44_03_private_edit_latency_below_module_level_baseline() {
    ensure_profiles();
    let project = TempProject::new("03");
    let session = Session::new();
    let warm = session
        .build(&project.input())
        .expect("warm build must pass");
    assert!(!warm.snapshot_id.is_empty());
    project.rewrite_module_01();

    // The comparison alternates five rounds and takes medians. A 2026-12-10
    // incident showed single-shot samples flip under a fully loaded machine
    // (incremental 258ms vs baseline 174ms while idle runs measure ~10x):
    // medians keep the discriminating power against a real regression while
    // absorbing scheduler noise.
    const ROUNDS: usize = 5;
    let mut incremental_samples = Vec::with_capacity(ROUNDS);
    let mut baseline_samples = Vec::with_capacity(ROUNDS);
    for round in 0..ROUNDS {
        let incremental_start = Instant::now();
        let incremental = session.check_with_mode(&project.input(), CacheMode::Default);
        incremental_samples.push(incremental_start.elapsed());
        assert!(
            incremental.ok,
            "incremental rerun must pass (round {round}): {:?}",
            incremental.diagnostics
        );

        let baseline_start = Instant::now();
        let baseline = session.check_with_mode(&project.input(), CacheMode::Full);
        baseline_samples.push(baseline_start.elapsed());
        assert!(
            baseline.ok,
            "module-level baseline rerun must pass (round {round}): {:?}",
            baseline.diagnostics
        );
    }
    incremental_samples.sort();
    baseline_samples.sort();
    let incremental_elapsed = incremental_samples[ROUNDS / 2];
    let baseline_elapsed = baseline_samples[ROUNDS / 2];

    println!(
        "p44 timings: incremental_private_edit={incremental_elapsed:?} module_level_full={baseline_elapsed:?} (medians of {ROUNDS} alternating rounds, samples inc={incremental_samples:?} base={baseline_samples:?})"
    );
    assert!(
        incremental_elapsed < baseline_elapsed,
        "a one-of-forty private edit must rebuild faster than the module-level full baseline (median incremental {incremental_elapsed:?} vs median baseline {baseline_elapsed:?}, inc={incremental_samples:?}, base={baseline_samples:?})"
    );
}

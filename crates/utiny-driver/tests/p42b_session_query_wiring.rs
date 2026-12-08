//! P4.2b contract: the five-layer query facade participates in real Session
//! runs. Every check registers source/toolchain fingerprints, the module
//! compile path consults Hir cells before re-analysis and publishes freshly
//! verified modules, and Session::query_stats exposes the counters.
//!
//! Strict TDD (AGENTS.md R2): red before the wiring exists -- query_stats
//! does not compile -- green after.

use std::fs;
use std::path::PathBuf;
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_core::project::ProjectInput;
use utiny_driver::{CacheMode, Session};

static ONCE: Once = Once::new();

fn ensure_profiles() {
    ONCE.call_once(|| {
        let _ = utiny_frontends::registry::FrontendRegistry::builtin();
    });
}

const MAIN_C_V1: &str = r#"extern int lib_op(void);

int main(void) {
    return lib_op();
}
"#;

const MAIN_C_V2: &str = r#"extern int lib_op(int);

int main(void) {
    return lib_op(1);
}
"#;

const LIB_C_V1: &str = r#"int lib_op(void) {
    return 7;
}
"#;

// Private-body edit: the exported signature is untouched, so the lib module's
// interface fingerprint stays identical and dependents must stay green.
const LIB_C_V2: &str = r#"static int secret(void) {
    return 42;
}

int lib_op(void) {
    return secret() - 35;
}
"#;

const LIB_C_V3: &str = r#"int lib_op(int x) {
    return x + 1;
}
"#;

const MODULES: &str = r#"[{"id":"app","language_profile":"c11/0.3","files":["src/main.c"]},{"id":"lib","language_profile":"c11/0.3","files":["src/lib.c"]}]"#;

fn manifest() -> String {
    format!(
        r#"{{"schema_version":2,"abi":"utiny.abi.v1","language_profile":"c11/0.3","target":"utiny-vm64-v2","entry_module":"app","include_dirs":["include"],"stdlib":false,"modules":{}}}"#,
        MODULES
    )
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str, main_c: &str, lib_c: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "utiny-p42b-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).expect("create src dir");
        fs::write(root.join("src/main.c"), main_c).expect("write main.c");
        fs::write(root.join("src/lib.c"), lib_c).expect("write lib.c");
        fs::write(root.join("project.json"), manifest()).expect("write project.json");
        Self(root)
    }

    fn rewrite(&self, rel: &str, contents: &str) {
        fs::write(self.0.join(rel), contents).expect("rewrite file");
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
fn test_p42b_01_warm_rerun_reuses_every_hir_cell() {
    ensure_profiles();
    let project = TempProject::new("01", MAIN_C_V1, LIB_C_V1);
    let session = Session::new();
    let first = session.check(&project.input());
    assert!(
        first.ok,
        "the first check must pass: {:?}",
        first.diagnostics
    );
    let before = stats_tuple(session.query_stats());
    let second = session.check(&project.input());
    assert!(
        second.ok,
        "the warm rerun must pass: {:?}",
        second.diagnostics
    );
    let after = stats_tuple(session.query_stats());
    assert_eq!(
        delta(before, after),
        (0, 2, 0),
        "a warm rerun must reuse both Hir cells without recomputing"
    );
}

#[test]
fn test_p42b_02_private_body_edit_recomputes_only_lib() {
    ensure_profiles();
    let project = TempProject::new("02", MAIN_C_V1, LIB_C_V1);
    let session = Session::new();
    let first = session.check(&project.input());
    assert!(
        first.ok,
        "baseline check must pass: {:?}",
        first.diagnostics
    );
    let before = stats_tuple(session.query_stats());
    project.rewrite("src/lib.c", LIB_C_V2);
    let second = session.check(&project.input());
    assert!(
        second.ok,
        "a private body edit must still pass: {:?}",
        second.diagnostics
    );
    let after = stats_tuple(session.query_stats());
    assert_eq!(
        delta(before, after),
        (1, 1, 1),
        "a private body edit recomputes lib only; app stays green because the lib interface fingerprint is unchanged"
    );
}

#[test]
fn test_p42b_03_full_run_matches_warm_run_outputs() {
    ensure_profiles();
    let project = TempProject::new("03", MAIN_C_V1, LIB_C_V1);
    let session = Session::new();
    let baseline = session.check(&project.input());
    assert!(
        baseline.ok,
        "baseline check must pass: {:?}",
        baseline.diagnostics
    );
    let warm = session.check(&project.input());
    assert!(warm.ok, "warm rerun must pass: {:?}", warm.diagnostics);
    let full = Session::new()
        .with_cache_mode(CacheMode::Full)
        .check(&project.input());
    assert!(full.ok, "full rerun must pass: {:?}", full.diagnostics);
    assert_eq!(
        warm.snapshot_id, baseline.snapshot_id,
        "a warm rerun must keep the snapshot stable"
    );
    assert_eq!(
        warm.snapshot_id, full.snapshot_id,
        "a full rerun must produce the same snapshot as the warm rerun"
    );
    let warm_codes: Vec<&str> = warm.diagnostics.iter().map(|d| d.code.as_str()).collect();
    let full_codes: Vec<&str> = full.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert_eq!(
        warm_codes, full_codes,
        "warm and full runs must agree on diagnostic codes"
    );
}

#[test]
fn test_p42b_04_interface_change_invalidates_dependents() {
    ensure_profiles();
    let project = TempProject::new("04", MAIN_C_V1, LIB_C_V1);
    let session = Session::new();
    let first = session.check(&project.input());
    assert!(
        first.ok,
        "baseline check must pass: {:?}",
        first.diagnostics
    );
    let before = stats_tuple(session.query_stats());
    project.rewrite("src/lib.c", LIB_C_V3);
    project.rewrite("src/main.c", MAIN_C_V2);
    let second = session.check(&project.input());
    assert!(
        second.ok,
        "an exported-signature change must still pass: {:?}",
        second.diagnostics
    );
    let after = stats_tuple(session.query_stats());
    assert_eq!(
        delta(before, after),
        (2, 0, 2),
        "an exported-signature change must invalidate both the lib cell and the dependent app cell"
    );
}

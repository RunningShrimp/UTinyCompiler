//! P5.1d: `Session::check_miri` temporal undefined-behavior tracing
//! (ADR-018 Phase 5 pillar 2: "check --miri" full-lifetime UB tracing).
//!
//! Contract: plain `check` accepts well-formed C programs untouched, while
//! `check_miri` additionally traces heap allocations through free/use and
//! rejects use-after-free (E-UB-USE-AFTER-FREE), double-free
//! (E-UB-DOUBLE-FREE) and uninitialized heap reads
//! (E-UB-UNINITIALIZED-READ) with the original allocation site and a span.
//!
//! Fixtures use a provider module that defines malloc/free so the pointer
//! flows from the CallExtern import into locals without any conversion
//! instruction (the stdlib malloc returns void* and would force a cast,
//! which erases the tracked site).

use std::fs;
use std::path::PathBuf;
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_core::diagnostic::Diagnostic;
use utiny_core::project::ProjectInput;
use utiny_driver::Session;

static PROFILES: Once = Once::new();
static SEQ: AtomicU64 = AtomicU64::new(0);

fn ensure_profiles() {
    PROFILES.call_once(|| {
        let _ = utiny_frontends::registry::FrontendRegistry::builtin();
    });
}

const DECLS: &str = "int *malloc(unsigned long size);\nvoid free(void *ptr);\n";

const UAF_MAIN: &str =
    "int main(void) {\n    int *p = malloc(8);\n    free(p);\n    return *p;\n}\n";

const DOUBLE_FREE_MAIN: &str =
    "int main(void) {\n    int *p = malloc(8);\n    free(p);\n    free(p);\n    return 0;\n}\n";

const CLEAN_MAIN: &str =
    "int main(void) {\n    int *p = malloc(8);\n    *p = 7;\n    free(p);\n    return 0;\n}\n";

const UNINIT_READ_MAIN: &str = "int main(void) {\n    int *p = malloc(8);\n    return *p;\n}\n";

const RELEASE_VIA_CALLEE_MAIN: &str = "void release(int *p) {\n    free(p);\n}\nint main(void) {\n    int *p = malloc(8);\n    release(p);\n    return *p;\n}\n";

// The Miri oracle identifies heap sites by imported symbol name (see
// utiny-ir/src/v2/verify/ub_lifetime/sites.rs), so the provider only needs
// linkable definitions of malloc/free. The R2-01 gate rejects mutable
// file-scope globals, so the backing store is a const pool.
const LIBC_PROVIDER: &str = "static const int pool[16];\nint *malloc(unsigned long size) {\n    (void)size;\n    return (int *)pool;\n}\nvoid free(void *ptr) {\n}\n";

struct TempProject {
    dir: PathBuf,
}

impl TempProject {
    fn new(tag: &str) -> Self {
        let seq = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "utiny-p51d-check-{}-{}-{}",
            tag,
            std::process::id(),
            seq
        ));
        fs::create_dir_all(dir.join("src")).expect("create temp src dir");
        fs::create_dir_all(dir.join("include")).expect("create temp include dir");
        Self { dir }
    }

    fn write(&self, rel: &str, content: &str) {
        let path = self.dir.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(path, content).expect("write fixture file");
    }

    fn input(&self) -> ProjectInput {
        let mut manifest = String::new();
        manifest.push_str("{\"schema_version\":2,\"abi\":\"utiny.abi.v1\",\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"entry_module\":\"main\",\"include_dirs\":[\"include\"],\"stdlib\":false,\"modules\":[{\"id\":\"main\",\"language_profile\":\"c11/0.3\",\"files\":[\"src/main.c\"]},{\"id\":\"libc\",\"language_profile\":\"c11/0.3\",\"files\":[\"src/libc.c\"]}]}");
        self.write("project.json", &manifest);
        ProjectInput::from_manifest_file(self.dir.join("project.json"))
            .expect("fixture manifest must load")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn outcome_codes(diagnostics: &[Diagnostic]) -> Vec<String> {
    diagnostics.iter().map(|d| d.code.clone()).collect()
}

fn project(body: &str, tag: &str) -> (TempProject, ProjectInput) {
    ensure_profiles();
    let project = TempProject::new(tag);
    let mut source = String::from(DECLS);
    source.push_str(body);
    project.write("src/main.c", &source);
    project.write("src/libc.c", LIBC_PROVIDER);
    let input = project.input();
    (project, input)
}

#[test]
fn t01_check_miri_flags_use_after_free_that_plain_check_accepts() {
    let (_p, input) = project(UAF_MAIN, "uaf");
    let plain = Session::new().check(&input);
    assert!(
        plain.ok,
        "plain check must accept a valid C program: {:?}",
        outcome_codes(&plain.diagnostics)
    );
    let plain_codes = outcome_codes(&plain.diagnostics);
    assert!(
        !plain_codes.iter().any(|c| c.starts_with("E-UB-")),
        "plain check must not emit UB codes: {plain_codes:?}"
    );
    let miri = Session::new().check_miri(&input);
    assert!(
        !miri.ok,
        "check_miri must reject the use-after-free program"
    );
    let hit = miri
        .diagnostics
        .iter()
        .find(|d| d.code == "E-UB-USE-AFTER-FREE")
        .expect("E-UB-USE-AFTER-FREE diagnostic must be present");
    assert!(
        hit.primary.is_some(),
        "UB diagnostic must carry a source span"
    );
    let message = hit.message.clone();
    assert!(
        message.contains("allocation site"),
        "message must name the allocation site: {message}"
    );
}

#[test]
fn t02_check_miri_flags_double_free() {
    let (_p, input) = project(DOUBLE_FREE_MAIN, "dfree");
    let plain = Session::new().check(&input);
    assert!(
        plain.ok,
        "plain check must accept the double-free program: {:?}",
        outcome_codes(&plain.diagnostics)
    );
    let miri = Session::new().check_miri(&input);
    assert!(!miri.ok, "check_miri must reject the double-free program");
    assert!(
        miri.diagnostics
            .iter()
            .any(|d| d.code == "E-UB-DOUBLE-FREE"),
        "expected E-UB-DOUBLE-FREE, got {:?}",
        outcome_codes(&miri.diagnostics)
    );
}

#[test]
fn t03_check_miri_accepts_clean_heap_usage() {
    let (_p, input) = project(CLEAN_MAIN, "clean");
    let miri = Session::new().check_miri(&input);
    assert!(
        miri.ok,
        "clean heap usage must pass check_miri: {:?}",
        outcome_codes(&miri.diagnostics)
    );
}

#[test]
fn t04_check_miri_flags_uninitialized_heap_read() {
    let (_p, input) = project(UNINIT_READ_MAIN, "uninit");
    let plain = Session::new().check(&input);
    assert!(
        plain.ok,
        "plain check must accept the uninitialized-read program: {:?}",
        outcome_codes(&plain.diagnostics)
    );
    let miri = Session::new().check_miri(&input);
    assert!(
        !miri.ok,
        "check_miri must reject the uninitialized heap read"
    );
    let hit = miri
        .diagnostics
        .iter()
        .find(|d| d.code == "E-UB-UNINITIALIZED-READ")
        .expect("E-UB-UNINITIALIZED-READ diagnostic must be present");
    assert!(
        hit.primary.is_some(),
        "UB diagnostic must carry a source span"
    );
}

#[test]
fn t05_check_miri_traces_free_effect_across_callee() {
    let (_p, input) = project(RELEASE_VIA_CALLEE_MAIN, "interop");
    let plain = Session::new().check(&input);
    assert!(
        plain.ok,
        "plain check must accept the cross-callee free program: {:?}",
        outcome_codes(&plain.diagnostics)
    );
    let miri = Session::new().check_miri(&input);
    assert!(
        !miri.ok,
        "check_miri must propagate the callee free effect into the caller"
    );
    let hit = miri
        .diagnostics
        .iter()
        .find(|d| d.code == "E-UB-USE-AFTER-FREE")
        .expect("E-UB-USE-AFTER-FREE diagnostic must be present");
    assert!(
        hit.primary.is_some(),
        "interprocedural UB diagnostic must carry a source span"
    );
}

const LEAK_MAIN: &str = "int main(void) {\n    int *p = malloc(8);\n    return 0;\n}\n";

const ESCAPE_MAIN: &str = "int *get(void) {\n    int *p = malloc(8);\n    return p;\n}\nint main(void) {\n    int *q = get();\n    free(q);\n    return 0;\n}\n";

#[test]
fn t06_check_miri_flags_leaked_allocation() {
    let (_p, input) = project(LEAK_MAIN, "leak");
    let plain = Session::new().check(&input);
    assert!(
        plain.ok,
        "plain check must accept the leaking program: {:?}",
        outcome_codes(&plain.diagnostics)
    );
    let miri = Session::new().check_miri(&input);
    assert!(!miri.ok, "check_miri must reject the leaking program");
    let hit = miri
        .diagnostics
        .iter()
        .find(|d| d.code == "E-UB-LEAK")
        .expect("E-UB-LEAK diagnostic must be present");
    assert!(
        hit.primary.is_some(),
        "leak diagnostic must carry a source span"
    );
    let message = hit.message.clone();
    assert!(
        message.contains("allocation site"),
        "message must name the allocation site: {message}"
    );
}

#[test]
fn t07_check_miri_allows_escaped_allocation() {
    let (_p, input) = project(ESCAPE_MAIN, "escape");
    let plain = Session::new().check(&input);
    assert!(
        plain.ok,
        "plain check must accept the escaping program: {:?}",
        outcome_codes(&plain.diagnostics)
    );
    let miri = Session::new().check_miri(&input);
    let codes = outcome_codes(&miri.diagnostics);
    assert!(
        miri.ok,
        "an allocation returned to the caller is not a leak: {codes:?}"
    );
    assert!(
        !codes.iter().any(|c| c == "E-UB-LEAK"),
        "escaped allocation must not be reported as a leak: {codes:?}"
    );
}

//! P5.1a: miri-mode run oracle (ADR-018 Phase 5, SPEC §? pending).
//!
//! Contract: "utiny run --miri" classifies memory/integer undefined-behavior
//! traps into E-MIRI-UB (preserving the underlying E-VM-* code and span),
//! rejects IR v1 artifacts with E-MIRI-UNSUPPORTED, and passes every
//! language-panic or budget diagnostic through untouched.

use std::fs;
use std::path::PathBuf;
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

use utiny_core::diagnostic::Diagnostic;
use utiny_core::project::ProjectInput;
use utiny_driver::Session;
use utiny_driver::artifact_io::{
    CommandError, DEFAULT_MAX_FRAMES, RunLimits, RunOutput, run_any_miri, run_any_with_frame_limit,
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
            std::env::temp_dir().join(format!("utiny-p51a-{}-{}-{}", tag, std::process::id(), seq));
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

    fn input(&self, manifest: &str) -> ProjectInput {
        self.write("project.json", manifest);
        ProjectInput::from_manifest_file(self.dir.join("project.json"))
            .expect("fixture manifest must load")
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn v2_manifest(entry: &str, modules: &str) -> String {
    let mut s = String::new();
    s.push_str("{\"schema_version\":2,\"abi\":\"utiny.abi.v1\",\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"entry_module\":\"");
    s.push_str(entry);
    s.push_str("\",\"include_dirs\":[\"include\"],\"stdlib\":false,\"modules\":");
    s.push_str(modules);
    s.push('}');
    s
}

fn modules_json(mods: &[(&str, &str)]) -> String {
    let mut s = String::from("[");
    for (i, (id, file)) in mods.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str("{\"id\":\"");
        s.push_str(id);
        s.push_str("\",\"language_profile\":\"c11/0.3\",\"files\":[\"");
        s.push_str(file);
        s.push_str("\"]}");
    }
    s.push(']');
    s
}

fn build_v2_project(
    tag: &str,
    entry: &str,
    modules: &[(&str, &str, &str)],
) -> (TempProject, PathBuf) {
    ensure_profiles();
    let project = TempProject::new(tag);
    let mut listing = Vec::new();
    for (id, file, content) in modules {
        project.write(file, content);
        listing.push((id.to_string(), file.to_string()));
    }
    let refs: Vec<(&str, &str)> = listing
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let manifest = v2_manifest(entry, &modules_json(&refs));
    let input = project.input(&manifest);
    let artifact = project.dir.join("app.utir");
    Session::new()
        .build_project_artifact(&input, &artifact)
        .expect("fixture v2 build must succeed");
    (project, artifact)
}

fn build_v1_project(tag: &str) -> (TempProject, PathBuf) {
    ensure_profiles();
    let project = TempProject::new(tag);
    project.write("main.c0", "int main(void) { return 7; }\n");
    let manifest = "{\"language_profile\":\"c0-safe/0.1\",\"target\":\"utiny-vm32-v1\",\"files\":[\"main.c0\"]}";
    let input = project.input(manifest);
    let artifact = project.dir.join("app.utir");
    Session::new()
        .build_project_artifact(&input, &artifact)
        .expect("fixture v1 build must succeed");
    (project, artifact)
}

fn expect_failed(error: CommandError) -> Box<Diagnostic> {
    match error {
        CommandError::Failed(d) => d,
        CommandError::Invalid(d) => panic!("expected Failed, got Invalid: {}", d.message),
    }
}

fn expect_invalid(error: CommandError) -> Box<Diagnostic> {
    match error {
        CommandError::Invalid(d) => d,
        CommandError::Failed(d) => panic!("expected Invalid, got Failed: {}", d.message),
    }
}

const OVERFLOW_LIB: &str = "int add_ints(int a, int b) {\n    return a + b;\n}\n";
const OVERFLOW_MAIN: &str =
    "int add_ints(int a, int b);\n\nint main(void) {\n    return add_ints(2147483647, 1);\n}\n";
const CLEAN_MAIN: &str = "int main(void) {\n    return 7;\n}\n";
const BUSY_MAIN: &str = "int main(void) {\n    while (1) {\n    }\n    return 0;\n}\n";

#[test]
fn test_p51a_01_miri_reports_ub_classification_for_signed_overflow() {
    let (_project, artifact) = build_v2_project(
        "overflow",
        "main",
        &[
            ("lib", "src/lib.c", OVERFLOW_LIB),
            ("main", "src/main.c", OVERFLOW_MAIN),
        ],
    );
    let error = run_any_miri(
        &artifact,
        None,
        None,
        RunLimits::default(),
        DEFAULT_MAX_FRAMES,
    )
    .expect_err("miri run must reject signed overflow");
    let diag = expect_failed(error);
    assert_eq!(diag.code, "E-MIRI-UB");
    assert!(
        diag.note.iter().any(|n| n.contains("E-VM-OVERFLOW")),
        "note must cite the underlying trap code, note: {:?}",
        diag.note
    );
    assert!(
        diag.primary.is_some(),
        "miri UB report must keep the trap span"
    );
}

#[test]
fn test_p51a_02_plain_run_preserves_vm_overflow_diagnostic() {
    let (_project, artifact) = build_v2_project(
        "overflow",
        "main",
        &[
            ("lib", "src/lib.c", OVERFLOW_LIB),
            ("main", "src/main.c", OVERFLOW_MAIN),
        ],
    );
    let error = run_any_with_frame_limit(
        &artifact,
        None,
        None,
        RunLimits::default(),
        DEFAULT_MAX_FRAMES,
    )
    .expect_err("plain run must reject signed overflow");
    let diag = expect_failed(error);
    assert_eq!(diag.code, "E-VM-OVERFLOW");
}

#[test]
fn test_p51a_03_miri_rejects_ir_v1_artifacts() {
    let (_project, artifact) = build_v1_project("v1miri");
    let error = run_any_miri(
        &artifact,
        None,
        None,
        RunLimits::default(),
        DEFAULT_MAX_FRAMES,
    )
    .expect_err("miri mode must reject IR v1 artifacts");
    let diag = expect_invalid(error);
    assert_eq!(diag.code, "E-MIRI-UNSUPPORTED");
}

#[test]
fn test_p51a_04_miri_runs_clean_program() {
    let (_project, artifact) =
        build_v2_project("clean", "main", &[("main", "src/main.c", CLEAN_MAIN)]);
    let (identity, output) = run_any_miri(
        &artifact,
        None,
        None,
        RunLimits::default(),
        DEFAULT_MAX_FRAMES,
    )
    .expect("clean program must run under miri");
    assert_eq!(identity.format, "utiny.ir.v2");
    match output {
        RunOutput::V2(res) => {
            let rendered: Vec<String> = res.values.iter().map(|v| v.display_cli()).collect();
            assert_eq!(rendered.join(" "), "7");
        }
        RunOutput::V1(_) => panic!("expected IR v2 run output"),
    }
}

#[test]
fn test_p51a_05_budget_exhaustion_passes_through_untouched() {
    let (_project, artifact) =
        build_v2_project("busy", "main", &[("main", "src/main.c", BUSY_MAIN)]);
    let error = run_any_miri(
        &artifact,
        None,
        None,
        RunLimits::default(),
        DEFAULT_MAX_FRAMES,
    )
    .expect_err("busy loop must exhaust the step budget");
    let diag = expect_failed(error);
    assert_eq!(diag.code, "E-VM-BUDGET");
}

#[test]
fn test_p51a_06_miri_codes_have_explain_rules() {
    let session = Session::new();
    assert!(
        session.explain("E-MIRI-UB", None).is_some(),
        "E-MIRI-UB must have an explain rule"
    );
    assert!(
        session.explain("E-MIRI-UNSUPPORTED", None).is_some(),
        "E-MIRI-UNSUPPORTED must have an explain rule"
    );
}

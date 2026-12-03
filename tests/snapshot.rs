use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use utiny_compiler::{CheckOutcome, FrontendRegistry, Manifest, ProjectInput, Session};

struct TempProject {
    path: PathBuf,
}

static TEMP_PROJECT_COUNTER: AtomicU64 = AtomicU64::new(1);

impl TempProject {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock must be after the Unix epoch")
            .as_nanos();
        let sequence = TEMP_PROJECT_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("utinycompiler-snapshot-{nonce}-{sequence}"));
        fs::create_dir_all(&path).expect("temporary project directory must be created");
        Self { path }
    }

    fn write(&self, relative: &str, contents: &str) {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("fixture parent directory must be created");
        }
        fs::write(path, contents).expect("fixture file must be written");
    }

    fn write_bytes(&self, relative: &str, contents: &[u8]) {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("fixture parent directory must be created");
        }
        fs::write(path, contents).expect("fixture file must be written");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn manifest(files: &[&str]) -> Manifest {
    Manifest {
        language_profile: "c0-safe/0.1".to_owned(),
        target: "utiny-vm32-v1".to_owned(),
        files: files.iter().map(|file| (*file).to_owned()).collect(),
    }
}

fn project_input(project: &TempProject, files: &[&str]) -> ProjectInput {
    ProjectInput::from_manifest(project.path.clone(), manifest(files))
}

fn diagnostic_category(outcome: &CheckOutcome) -> &str {
    outcome
        .diagnostics
        .first()
        .map(|diagnostic| diagnostic.category.as_str())
        .expect("invalid input must have a diagnostic category")
}

#[test]
fn test_snapshot_01_builtin_profiles_registered_deterministically() {
    let reg = FrontendRegistry::builtin();
    let profiles = reg.profiles();
    assert!(profiles.contains(&"c0-safe/0.1"));
    assert!(profiles.contains(&"go0/0.1"));
    assert!(profiles.contains(&"c11/0.2"));
    assert!(profiles.contains(&"go1/0.2"));
    assert!(profiles.contains(&"c11/0.3"));
    assert!(profiles.contains(&"go1/0.3"));
    assert!(profiles.contains(&"c23/0.4"));
    assert!(profiles.contains(&"go1.27/0.4"));
    assert!(profiles.contains(&"minilang/0.1"));
}

#[test]
fn test_snapshot_02_capture_explicit_files_in_canonical_order() {
    let project = TempProject::new();
    project.write("main.c0", "int main(void) { return 6; }\n");
    project.write("lib.c0", "int helper(void) { return 1; }\n");

    let snap = project_input(&project, &["main.c0", "lib.c0"])
        .capture()
        .expect("capture");
    let names: Vec<&str> = snap.files.iter().map(|f| f.logical_path.as_str()).collect();
    assert_eq!(names, vec!["lib.c0", "main.c0"]);
    assert!(snap.id.starts_with("sha256:"));
}

#[test]
fn test_snapshot_03_invalid_project_input_returns_classified_diagnostics() {
    let project = TempProject::new();
    project.write("main.c0", "int main(void) { return 6; }\n");

    let cases = [
        (
            Manifest {
                language_profile: "c0-unknown/0.1".to_owned(),
                ..manifest(&["main.c0"])
            },
            "project_config",
        ),
        (
            Manifest {
                target: "native-host".to_owned(),
                ..manifest(&["main.c0"])
            },
            "target_limitation",
        ),
        (manifest(&["missing.c0"]), "project_config"),
        (manifest(&["../outside.c0"]), "project_config"),
        (manifest(&["main.c0", "main.c0"]), "project_config"),
    ];

    for (invalid_manifest, expected_category) in cases {
        let outcome = Session::new().check(&ProjectInput::from_manifest(
            project.path.clone(),
            invalid_manifest,
        ));
        assert!(!outcome.ok);
        assert_eq!(diagnostic_category(&outcome), expected_category);
        assert!(
            outcome
                .diagnostics
                .first()
                .is_some_and(|diagnostic| !diagnostic.help.is_empty())
        );
        assert!(outcome.snapshot_id.is_none());
    }
}

#[test]
fn test_snapshot_04_explicit_manifest_reads_only_listed_files() {
    let project = TempProject::new();
    project.write("main.c0", "int main(void) { return 6; }\n");
    project.write("unlisted.c0", "int hidden(void) { return 99; }\n");

    let snap = project_input(&project, &["main.c0"])
        .capture()
        .expect("capture");
    assert_eq!(snap.files.len(), 1);
    assert_eq!(snap.files[0].logical_path, "main.c0");
}

#[test]
fn test_snapshot_05_same_sources_in_manifest_order_have_same_snapshot() {
    let project = TempProject::new();
    project.write("main.c0", "int main(void) { return 6; }\n");
    project.write("lib.c0", "int helper(void) { return 1; }\n");

    let first = Session::new().check(&project_input(&project, &["main.c0", "lib.c0"]));
    let second = Session::new().check(&project_input(&project, &["lib.c0", "main.c0"]));

    assert!(first.ok);
    assert!(second.ok);
    assert_eq!(first.snapshot_id, second.snapshot_id);
}

#[test]
fn test_snapshot_06_source_change_changes_snapshot() {
    let project = TempProject::new();
    project.write("main.c0", "int main(void) { return 6; }\n");

    let first = Session::new().check(&project_input(&project, &["main.c0"]));
    project.write("main.c0", "int main(void) { return 7; }\n");
    let second = Session::new().check(&project_input(&project, &["main.c0"]));

    assert!(first.ok);
    assert!(second.ok);
    assert_ne!(first.snapshot_id, second.snapshot_id);
}

#[test]
fn test_snapshot_07_invalid_utf8_keeps_snapshot_and_reports_diagnostic() {
    let project = TempProject::new();
    project.write_bytes("main.c0", &[0xff, 0xfe]);

    let outcome = Session::new().check(&project_input(&project, &["main.c0"]));

    assert!(!outcome.ok);
    assert!(outcome.snapshot_id.is_some());
    assert_eq!(outcome.diagnostics[0].code, "E-INPUT-UTF8");
}

#[test]
fn test_snapshot_08_profile_change_changes_snapshot() {
    let project = TempProject::new();
    project.write("main.src", "main\n");

    let c0 = ProjectInput::from_manifest(
        project.path.clone(),
        Manifest {
            language_profile: "c0-safe/0.1".to_owned(),
            target: "utiny-vm32-v1".to_owned(),
            files: vec!["main.src".to_owned()],
        },
    )
    .capture()
    .expect("c0 snap");
    let go0 = ProjectInput::from_manifest(
        project.path.clone(),
        Manifest {
            language_profile: "go0/0.1".to_owned(),
            target: "utiny-vm32-v1".to_owned(),
            files: vec!["main.src".to_owned()],
        },
    )
    .capture()
    .expect("go0 snap");

    assert_ne!(c0.id, go0.id);
}

#[test]
fn test_snapshot_09_invalid_utf8_preserves_snapshot_identity() {
    let project = TempProject::new();
    fs::write(project.path.join("main.c0"), [0xff, 0xfe, 0x00])
        .expect("invalid UTF-8 fixture must be written");

    let outcome = Session::new().check(&project_input(&project, &["main.c0"]));

    assert!(!outcome.ok);
    assert!(outcome.snapshot_id.is_some());
    assert_eq!(outcome.diagnostics[0].code, "E-INPUT-UTF8");
}

#[test]
fn test_snapshot_10_rejects_unsafe_manifest_path_forms() {
    let project = TempProject::new();
    project.write("main.c0", "int main(void) { return 0; }\n");
    let absolute = project.path.join("main.c0").to_string_lossy().into_owned();

    for path in [absolute.as_str(), "main\\main.c0", "./main.c0", ""] {
        let outcome = Session::new().check(&project_input(&project, &[path]));
        assert!(!outcome.ok, "path {path:?} must fail");
        assert_eq!(outcome.diagnostics[0].code, "E-PROJECT-INVALID-PATH");
    }
}

#[cfg(unix)]
#[test]
fn test_snapshot_11_rejects_symlink_and_duplicate_physical_file() {
    let project = TempProject::new();
    project.write("main.c0", "int main(void) { return 0; }\n");
    std::os::unix::fs::symlink("main.c0", project.path.join("alias.c0"))
        .expect("symlink fixture must be created");
    fs::hard_link(project.path.join("main.c0"), project.path.join("hard.c0"))
        .expect("hard-link fixture must be created");

    let symlink = Session::new().check(&project_input(&project, &["alias.c0"]));
    assert!(!symlink.ok);
    assert_eq!(symlink.diagnostics[0].code, "E-PROJECT-NONREGULAR-FILE");

    let duplicate = Session::new().check(&project_input(&project, &["main.c0", "hard.c0"]));
    assert!(!duplicate.ok);
    assert_eq!(
        duplicate.diagnostics[0].code,
        "E-PROJECT-DUPLICATE-PHYSICAL-FILE"
    );
}

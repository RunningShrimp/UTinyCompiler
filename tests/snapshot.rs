use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use utiny_compiler::{CapabilitiesQuery, Manifest, ProjectInput, Request, Session, Status};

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

fn inspect_request(project: &TempProject, files: &[&str]) -> Request {
    Request::ProjectInspect(ProjectInput::from_manifest(
        project.path.clone(),
        manifest(files),
    ))
}

fn diagnostic_category(response: &utiny_compiler::Response) -> &str {
    response
        .diagnostics
        .first()
        .map(|diagnostic| diagnostic.category.as_str())
        .expect("invalid input must have a diagnostic category")
}

#[test]
fn test_cap_01_capabilities_returns_versioned_supported_features() {
    let response = Session::new().execute(Request::Capabilities(CapabilitiesQuery {
        language_profile: Some("c0-safe/0.1".to_owned()),
        target: Some("utiny-vm32-v1".to_owned()),
        operation: Some("project.inspect".to_owned()),
    }));

    assert_eq!(response.status, Status::Ok);
    assert_eq!(response.snapshot_id, None);
    assert_eq!(response.result["supported"], Value::Bool(true));
    assert_eq!(response.result["language_profile"], "c0-safe/0.1");
    assert_eq!(response.result["target"], "utiny-vm32-v1");
    assert!(response.result["features"].as_array().is_some());
    assert!(response.result["version"].as_str().is_some());
}

#[test]
fn test_cap_02_project_inspect_captures_explicit_snapshot_without_ir() {
    let project = TempProject::new();
    project.write("main.c0", "int main(void) { return 6; }\n");
    project.write("lib.c0", "int helper(void) { return 1; }\n");

    let response = Session::new().execute(inspect_request(&project, &["main.c0", "lib.c0"]));

    assert_eq!(response.status, Status::Ok);
    assert!(response.snapshot_id.is_some());
    assert_eq!(
        response.result["files"],
        serde_json::json!(["lib.c0", "main.c0"])
    );
    assert!(response.result["constraints"].as_array().is_some());
    assert!(response.result.get("ir").is_none() || response.result["ir"].is_null());
}

#[test]
fn test_cap_03_invalid_project_input_returns_classified_diagnostics() {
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
        let response = Session::new().execute(Request::ProjectInspect(
            ProjectInput::from_manifest(project.path.clone(), invalid_manifest),
        ));

        assert_eq!(response.status, Status::Failed);
        assert_eq!(diagnostic_category(&response), expected_category);
        assert!(
            response
                .diagnostics
                .first()
                .is_some_and(|diagnostic| !diagnostic.help.is_empty())
        );
        assert!(response.snapshot_id.is_none());
    }
}

#[test]
fn test_cap_04_project_inspect_reads_only_manifest_files() {
    let project = TempProject::new();
    project.write("main.c0", "int main(void) { return 6; }\n");
    project.write("unlisted.c0", "int hidden(void) { return 99; }\n");

    let response = Session::new().execute(inspect_request(&project, &["main.c0"]));

    assert_eq!(response.status, Status::Ok);
    assert_eq!(response.result["files"], serde_json::json!(["main.c0"]));
    assert!(
        !response.result["files"]
            .as_array()
            .expect("inspect files must be an array")
            .iter()
            .any(|file| file == "unlisted.c0")
    );
}

#[test]
fn test_cap_02_same_sources_in_manifest_order_have_same_snapshot() {
    let project = TempProject::new();
    project.write("main.c0", "int main(void) { return 6; }\n");
    project.write("lib.c0", "int helper(void) { return 1; }\n");

    let first = Session::new().execute(inspect_request(&project, &["main.c0", "lib.c0"]));
    let second = Session::new().execute(inspect_request(&project, &["lib.c0", "main.c0"]));

    assert_eq!(first.status, Status::Ok);
    assert_eq!(second.status, Status::Ok);
    assert_eq!(first.snapshot_id, second.snapshot_id);
}

#[test]
fn test_cap_02_source_change_changes_snapshot() {
    let project = TempProject::new();
    project.write("main.c0", "int main(void) { return 6; }\n");

    let first = Session::new().execute(inspect_request(&project, &["main.c0"]));
    project.write("main.c0", "int main(void) { return 7; }\n");
    let second = Session::new().execute(inspect_request(&project, &["main.c0"]));

    assert_eq!(first.status, Status::Ok);
    assert_eq!(second.status, Status::Ok);
    assert_ne!(first.snapshot_id, second.snapshot_id);
}

#[test]
fn test_cap_02_invalid_utf8_keeps_snapshot_and_reports_diagnostic() {
    let project = TempProject::new();
    project.write_bytes("main.c0", &[0xff, 0xfe]);

    let response = Session::new().execute(inspect_request(&project, &["main.c0"]));

    assert_eq!(response.status, Status::Failed);
    assert!(response.snapshot_id.is_some());
    assert_eq!(response.diagnostics[0].code, "E-INPUT-UTF8");
}

#[test]
fn test_cap_02_profile_change_changes_snapshot() {
    let project = TempProject::new();
    project.write("main.src", "main\n");

    let c0 = Session::new().execute(Request::ProjectInspect(ProjectInput::from_manifest(
        project.path.clone(),
        Manifest {
            language_profile: "c0-safe/0.1".to_owned(),
            target: "utiny-vm32-v1".to_owned(),
            files: vec!["main.src".to_owned()],
        },
    )));
    let go0 = Session::new().execute(Request::ProjectInspect(ProjectInput::from_manifest(
        project.path.clone(),
        Manifest {
            language_profile: "go0/0.1".to_owned(),
            target: "utiny-vm32-v1".to_owned(),
            files: vec!["main.src".to_owned()],
        },
    )));

    assert_eq!(c0.status, Status::Ok);
    assert_eq!(go0.status, Status::Ok);
    assert_ne!(c0.snapshot_id, go0.snapshot_id);
}

#[test]
fn test_cap_02_invalid_utf8_preserves_snapshot_identity() {
    let project = TempProject::new();
    fs::write(project.path.join("main.c0"), [0xff, 0xfe, 0x00])
        .expect("invalid UTF-8 fixture must be written");

    let response = Session::new().execute(inspect_request(&project, &["main.c0"]));

    assert_eq!(response.status, Status::Failed);
    assert!(response.snapshot_id.is_some());
    assert_eq!(response.diagnostics[0].code, "E-INPUT-UTF8");
}

#[test]
fn test_cap_03_rejects_unsafe_manifest_path_forms() {
    let project = TempProject::new();
    project.write("main.c0", "int main(void) { return 0; }\n");
    let absolute = project.path.join("main.c0").to_string_lossy().into_owned();

    for path in [absolute.as_str(), "main\\main.c0", "./main.c0", ""] {
        let response = Session::new().execute(inspect_request(&project, &[path]));
        assert_eq!(response.status, Status::Failed, "path {path:?} must fail");
        assert_eq!(response.diagnostics[0].code, "E-PROJECT-INVALID-PATH");
    }
}

#[cfg(unix)]
#[test]
fn test_cap_03_rejects_symlink_and_duplicate_physical_file() {
    let project = TempProject::new();
    project.write("main.c0", "int main(void) { return 0; }\n");
    std::os::unix::fs::symlink("main.c0", project.path.join("alias.c0"))
        .expect("symlink fixture must be created");
    fs::hard_link(project.path.join("main.c0"), project.path.join("hard.c0"))
        .expect("hard-link fixture must be created");

    let symlink = Session::new().execute(inspect_request(&project, &["alias.c0"]));
    assert_eq!(symlink.status, Status::Failed);
    assert_eq!(symlink.diagnostics[0].code, "E-PROJECT-NONREGULAR-FILE");

    let duplicate = Session::new().execute(inspect_request(&project, &["main.c0", "hard.c0"]));
    assert_eq!(duplicate.status, Status::Failed);
    assert_eq!(
        duplicate.diagnostics[0].code,
        "E-PROJECT-DUPLICATE-PHYSICAL-FILE"
    );
}

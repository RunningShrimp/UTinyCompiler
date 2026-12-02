use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use utiny_compiler::driver::evidence::VerificationPlan;
use utiny_compiler::{Manifest, ProjectInput, Request, Response, Session, Status};

struct Project(ProjectInput);

impl Project {
    fn go0(source: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "utiny-verification-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("main.go"), source).unwrap();
        Self(ProjectInput::from_manifest(
            root,
            Manifest {
                language_profile: "go0/0.1".to_owned(),
                target: "utiny-vm32-v1".to_owned(),
                files: vec!["main.go".to_owned()],
            },
        ))
    }

    fn verify(&self, plan: Value) -> Response {
        let plan: VerificationPlan = serde_json::from_value(plan).unwrap();
        Session::new().execute(Request::Verify(self.0.clone(), plan))
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0.root);
    }
}

#[test]
fn test_evid_01_checks_bind_to_one_snapshot_and_resolve_evidence() {
    let project =
        Project::go0("package main\nfunc main() {}\nfunc twice(x int) int { return x * 2 }");
    let snapshot = project.0.capture().unwrap().id;
    let response = project.verify(json!({
        "checks": [
            {"id":"case", "required":true, "dependencies":["build"], "kind":"run",
             "entry":"twice", "args":[{"kind":"i32","value":21}],
             "expected":{"kind":"i32","value":42}},
            {"id":"build","required":true,"dependencies":["frontend"],"kind":"build"},
            {"id":"frontend","required":true,"kind":"check"}
        ]
    }));
    assert_eq!(response.status, Status::Ok);
    assert_eq!(response.snapshot_id.as_deref(), Some(snapshot.as_str()));
    assert_eq!(response.result["schema_version"], "verification.v1");
    assert_eq!(response.result["snapshot_id"], snapshot);
    assert_eq!(response.result["overall_status"], "complete_pass");
    assert!(
        response.result["invocation"]["arguments_digest"]
            .as_str()
            .unwrap()
            .starts_with("sha256:")
    );
    let evidence = response.result["evidence"].as_object().unwrap();
    for check in response.result["checks"].as_array().unwrap() {
        assert_eq!(check["status"], "passed");
        let reference = check["evidence_refs"][0].as_str().unwrap();
        assert_eq!(evidence[reference]["snapshot_id"], snapshot);
    }
}

#[test]
fn test_evid_02_expected_old_snapshot_stops_all_checks() {
    let project = Project::go0("package main\nfunc main() {}");
    let old = project.0.capture().unwrap().id;
    fs::write(
        project.0.root.join("main.go"),
        "package main\nfunc main() { return }",
    )
    .unwrap();
    let response = project.verify(json!({
        "expect_snapshot":old,
        "checks":[{"id":"build","required":true,"kind":"build"}]
    }));
    assert_eq!(response.status, Status::Error);
    assert_ne!(response.snapshot_id.as_deref(), Some(old.as_str()));
    assert_eq!(response.diagnostics[0].code, "E-VERIFY-SNAPSHOT");
    assert_eq!(response.result["checks"][0]["status"], "not_run");
}

#[test]
fn test_evid_04_fault_assertion_cannot_pass_on_budget_exhaustion() {
    let project = Project::go0("package main\nfunc main() { for {} }");
    let response = project.verify(json!({
        "checks":[{"id":"run","required":true,"kind":"run","max_steps":4,
                   "expected":{"kind":"fault","code":"E-VM-BUDGET"}}]
    }));
    assert_eq!(response.result["overall_status"], "error");
    assert_eq!(response.result["checks"][0]["status"], "error");
    assert_eq!(response.diagnostics[0].code, "E-VM-BUDGET");
}

#[test]
fn test_evid_04_expected_language_fault_preserves_its_original_diagnostic() {
    let project =
        Project::go0("package main\nfunc main() {}\nfunc divide(x int) int { return 1 / x }");
    let response = project.verify(json!({
        "checks":[{"id":"divide","required":true,"kind":"run","entry":"divide",
                   "args":[{"kind":"i32","value":0}],
                   "expected":{"kind":"fault","code":"E-VM-DIVIDE-BY-ZERO"}}]
    }));
    assert_eq!(response.status, Status::Ok);
    assert_eq!(response.result["checks"][0]["status"], "passed");
    let observation = &response.result["evidence"]["ev:divide"]["observation"];
    assert_eq!(observation["actual"]["kind"], "fault");
    assert_eq!(observation["diagnostic"]["primary"]["file"], "main.go");
    assert!(response.diagnostics.is_empty());
}

#[test]
fn test_evid_01_failed_required_check_precedes_errors_and_blocks_dependents() {
    let project = Project::go0("package main\nfunc main() {}");
    let response = project.verify(json!({
        "checks":[
            {"id":"wrong","required":true,"kind":"run","expected":{"kind":"i32","value":5}},
            {"id":"wrong-args","required":true,"kind":"run","args":[{"kind":"bool","value":true}],
             "expected":{"kind":"unit"}},
            {"id":"dependent","required":true,"kind":"check","dependencies":["wrong"]}
        ]
    }));
    assert_eq!(response.status, Status::Failed);
    assert_eq!(response.result["overall_status"], "complete_fail");
    assert_eq!(response.result["checks"][1]["status"], "error");
    assert_eq!(response.result["checks"][2]["status"], "blocked");
}

#[test]
fn test_evid_01_reports_empty_and_optional_checks() {
    let project = Project::go0("package main\nfunc main() {}");
    assert_eq!(
        project.verify(json!({"checks":[]})).result["overall_status"],
        "not_requested"
    );
    let optional =
        project.verify(json!({"checks":[{"id":"optional","kind":"check","required":false}]}));
    assert_eq!(optional.status, Status::Partial);
    assert_eq!(optional.result["checks"][0]["status"], "passed");
}

#[test]
fn test_evid_02_rejects_invalid_dependency_graphs() {
    let project = Project::go0("package main\nfunc main() {}");
    for checks in [
        json!([{"id":"a","kind":"check","required":true},{"id":"a","kind":"check","required":true}]),
        json!([{"id":"a","kind":"check","required":true,"dependencies":["missing"]}]),
        json!([{"id":"a","kind":"check","required":true,"dependencies":["b"]},
               {"id":"b","kind":"check","required":true,"dependencies":["a"]}]),
    ] {
        let response = project.verify(json!({"checks":checks}));
        assert_eq!(response.status, Status::Error);
        assert_eq!(response.diagnostics[0].code, "E-VERIFY-PLAN");
        assert_eq!(response.result["checks"][0]["status"], "not_run");
    }
}

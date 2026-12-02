use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;
use utiny_compiler::{
    CapabilitiesQuery, Manifest, ProjectInput, QueryRequest, Request, Session, SourceSelector,
    Status, SymbolSelector,
};

static NEXT: AtomicU64 = AtomicU64::new(1);

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "utiny-semantic-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        Self { root }
    }

    fn write(&self, name: &str, source: &str) {
        fs::write(self.root.join(name), source).unwrap();
    }

    fn input(&self, files: &[&str]) -> ProjectInput {
        self.profile_input("c0-safe/0.1", files)
    }

    fn profile_input(&self, profile: &str, files: &[&str]) -> ProjectInput {
        ProjectInput::from_manifest(
            self.root.clone(),
            Manifest {
                language_profile: profile.to_owned(),
                target: "utiny-vm32-v1".to_owned(),
                files: files.iter().map(|file| (*file).to_owned()).collect(),
            },
        )
    }
}

#[test]
fn go0_reference_resolves_the_shadowing_local_and_rejects_a_stale_id() {
    let fixture = Fixture::new();
    let source =
        "package main\nfunc main() {\n var n int\n {\n n := 2\n n = n + 1\n }\n n = 3\n}\n";
    fixture.write("main.go", source);
    let input = fixture.profile_input("go0/0.1", &["main.go"]);
    let session = Session::new();
    let query = session.execute(Request::Query(QueryRequest {
        input: input.clone(),
        kind: "references".to_owned(),
        at: Some(SourceSelector {
            file: "main.go".to_owned(),
            byte: source.find("n := 2").unwrap(),
        }),
        symbol: None,
    }));
    assert_eq!(query.status, Status::Ok, "{:?}", query.diagnostics);
    let references = query.result["items"].as_array().unwrap();
    assert_eq!(references.len(), 2);
    assert_eq!(
        references[0]["source"]["start"],
        source.find("n = n + 1").unwrap()
    );
    let symbol_id = references[0]["entity"]["id"].as_str().unwrap().to_owned();
    let snapshot_id = query.snapshot_id.unwrap();
    fixture.write("main.go", &source.replace("n := 2", "n := 4"));
    let stale = session.execute(Request::Query(QueryRequest {
        input,
        kind: "symbol".to_owned(),
        at: None,
        symbol: Some(SymbolSelector {
            symbol_id,
            snapshot_id,
        }),
    }));
    assert_eq!(stale.status, Status::Partial);
    assert_eq!(stale.result["unknown"][0]["reason"], "id_mismatch");
    assert_eq!(stale.result["items"], json!([]));
}

#[test]
fn impact_reports_missing_baseline_with_current_snapshot() {
    let fixture = Fixture::new();
    fixture.write("main.c0", "int main(void) { return 0; }");
    let current = fixture.input(&["main.c0"]);
    let response = Session::new().execute(Request::Impact(utiny_compiler::ImpactRequest {
        current,
        baseline: fixture.input(&["lost.c0"]),
        expected_baseline: None,
    }));
    assert_eq!(response.status, Status::Partial);
    assert!(response.snapshot_id.is_some());
    assert_eq!(
        response.result["unknown"][0]["reason"],
        "baseline_unavailable"
    );
}

#[test]
fn position_queries_distinguish_absence_incomplete_analysis_and_out_of_scope() {
    let fixture = Fixture::new();
    let source = "int main(void) { return 0; }";
    fixture.write("main.c0", source);
    let input = fixture.input(&["main.c0"]);
    let session = Session::new();
    let query = |file: &str, byte| {
        let response = session.execute(Request::Query(QueryRequest {
            input: input.clone(),
            kind: "symbol".to_owned(),
            at: Some(SourceSelector {
                file: file.to_owned(),
                byte,
            }),
            symbol: None,
        }));
        assert_eq!(response.status, Status::Partial, "{file}:{byte}");
        assert_eq!(response.result["items"], json!([]));
        response.result["unknown"][0]["reason"].clone()
    };
    assert_eq!(query("main.c0", 3), "not_found");
    assert_eq!(query("main.c0", source.len()), "out_of_scope");
    assert_eq!(query("other.c0", 0), "out_of_scope");

    let source = "int main(void) { return missing(); }";
    fixture.write("main.c0", source);
    assert_eq!(query("main.c0", 3), "not_computed");
    assert_eq!(
        query("main.c0", source.find("missing").unwrap()),
        "unresolved"
    );
}

#[test]
fn impact_matches_functions_by_name_and_logical_file() {
    let baseline = Fixture::new();
    let current = Fixture::new();
    baseline.write("original.c0", "int helper(void) { return 7; }");
    current.write("renamed.c0", "int helper(void) { return 7; }");
    let response = Session::new().execute(Request::Impact(utiny_compiler::ImpactRequest {
        current: current.input(&["renamed.c0"]),
        baseline: baseline.input(&["original.c0"]),
        expected_baseline: None,
    }));
    let changes = response.result["changed"].as_array().unwrap();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0]["status"], "removed");
    assert_eq!(changes[0]["before"]["source"]["file"], "original.c0");
    assert_eq!(changes[1]["status"], "added");
    assert_eq!(changes[1]["after"]["source"]["file"], "renamed.c0");
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn query_calls_returns_snapshot_bound_direct_edges() {
    let fixture = Fixture::new();
    fixture.write(
        "main.c0",
        "int helper(void); int main(void) { return helper(); }",
    );
    fixture.write("helper.c0", "int helper(void) { return 7; }");
    let response = Session::new().execute(Request::Query(utiny_compiler::QueryRequest {
        input: fixture.input(&["main.c0", "helper.c0"]),
        kind: "calls".to_owned(),
        at: None,
        symbol: None,
    }));

    assert_eq!(response.status, Status::Ok);
    assert_eq!(response.operation, "calls");
    assert!(response.snapshot_id.is_some());
    assert_eq!(response.result["unknown"], json!([]));
    let items = response.result["items"].as_array().unwrap();
    assert!(
        items
            .iter()
            .any(|item| { item["caller"]["name"] == "main" && item["callee"]["name"] == "helper" })
    );
}

#[test]
fn impact_reports_changed_function_and_direct_caller() {
    let baseline_fixture = Fixture::new();
    let current_fixture = Fixture::new();
    baseline_fixture.write(
        "main.c0",
        "int helper(void); int main(void) { return helper(); }",
    );
    baseline_fixture.write("helper.c0", "int helper(void) { return 7; }");
    current_fixture.write(
        "main.c0",
        "int helper(void); int main(void) { return helper(); }",
    );
    current_fixture.write("helper.c0", "int helper(void) { return 8; }");
    let baseline = baseline_fixture.input(&["main.c0", "helper.c0"]);
    let current = current_fixture.input(&["main.c0", "helper.c0"]);
    let response = Session::new().execute(Request::Impact(utiny_compiler::ImpactRequest {
        baseline,
        current,
        expected_baseline: None,
    }));

    assert_eq!(response.status, Status::Ok);
    assert_eq!(response.operation, "impact");
    assert_ne!(
        response.result["baseline_snapshot_id"],
        response
            .snapshot_id
            .clone()
            .map_or(json!(null), |id| json!(id))
    );
    assert!(
        response.result["changed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "helper")
    );
    assert!(
        response.result["direct_callers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "main")
    );
}

#[test]
fn capabilities_advertise_query_and_impact_operations() {
    let response = Session::new().execute(Request::Capabilities(CapabilitiesQuery {
        language_profile: None,
        target: None,
        operation: Some("query".to_owned()),
    }));

    assert_eq!(response.status, Status::Ok);
    assert!(
        response.result["features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "query")
    );
    assert!(
        response.result["features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "impact")
    );
}

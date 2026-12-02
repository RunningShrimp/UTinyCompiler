use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use serde_json::json;
use utiny_compiler::driver::CacheMode;
use utiny_compiler::driver::evidence::VerificationPlan;
use utiny_compiler::{Manifest, ProjectInput, QueryRequest, Request, Response, Session, Status};

#[test]
fn test_inc_01_file_reuse_matches_full_across_edits_for_both_languages() {
    for (profile, extension) in [("c0-safe/0.1", "c"), ("go0/0.1", "go")] {
        let fixture = Fixture::new();
        let is_c0 = extension == "c";
        let session = Session::new();
        let full_session = Session::new().with_cache_mode(CacheMode::Full);
        let manifest = fixture.0.join("project.json");
        let incremental_artifact = fixture.0.join("incremental.utir");
        let full_artifact = fixture.0.join("full.utir");
        for index in 0..100 {
            let edit = index % 12;
            let value = if edit == 10 { 2 } else { 1 };
            let (input, error) = edited_project(&fixture, profile, extension, index, value);
            fs::write(&manifest, serde_json::to_vec(&input.manifest).unwrap()).unwrap();
            let incremental =
                session.execute(Request::CheckWithMode(input.clone(), CacheMode::Default));
            let full = session.execute(Request::CheckWithMode(input.clone(), CacheMode::Full));
            assert_eq!(full.result["reuse"]["hits"], 0);
            let scanned = full.result["reuse"]["files"].as_array().unwrap();
            assert!(!scanned.is_empty());
            assert!(scanned.iter().all(|file| file["reason"] == "forced_full"));
            let hits = incremental.result["reuse"]["hits"].as_u64().unwrap();
            assert_eq!(hits > 0, index > 0, "{profile} edit {index}");
            let code = incremental
                .diagnostics
                .first()
                .map(|item| item.code.as_str());
            assert_eq!(code, error, "{profile} edit {index}");
            assert_equal_results(incremental, full);

            for kind in ["symbol", "type", "references", "calls", "dependencies"] {
                let request = Request::Query(QueryRequest {
                    input: input.clone(),
                    kind: kind.to_owned(),
                    at: None,
                    symbol: None,
                });
                assert_equal_results(
                    session.execute(request.clone()),
                    full_session.execute(request),
                );
            }
            let expected = if is_c0 { json!(value) } else { json!(null) };
            let request = Request::Build(input.clone());
            let build = session.execute(request.clone());
            if error.is_none() {
                assert_eq!(build.status, Status::Ok, "{profile} edit {index}");
                assert_eq!(build.result["language_result"], expected);
            }
            assert_equal_results(build, full_session.execute(request));
            let request = Request::Verify(input, plan(is_c0, value));
            assert_equal_results(
                session.execute(request.clone()),
                full_session.execute(request),
            );

            let incremental = session.build_artifact(&manifest, &incremental_artifact);
            let full = full_session.build_artifact(&manifest, &full_artifact);
            let built = incremental.status == Status::Ok;
            assert_equal_results(incremental, full);
            assert_eq!(built, error.is_none(), "{profile} edit {index}");
            if built {
                assert_eq!(
                    fs::read(&incremental_artifact).unwrap(),
                    fs::read(&full_artifact).unwrap(),
                    "{profile} edit {index} produced different serialized IR"
                );
            }
        }
    }
}

fn edited_project(
    fixture: &Fixture,
    profile: &str,
    extension: &str,
    index: usize,
    value: i32,
) -> (ProjectInput, Option<&'static str>) {
    let edit = index % 12;
    let is_c0 = extension == "c";
    let call = if edit == 1 { "missing()" } else { "answer()" };
    let (anchor, main, helper, error) = if is_c0 {
        let prototype = if edit == 9 { "" } else { "int answer(void);" };
        let body = if edit == 8 {
            "int n = 0; { int n = answer(); return n; }".to_owned()
        } else {
            format!("return {call};")
        };
        let error = match edit {
            1 | 9 => Some("E-C0-DECLARATION"),
            3 => Some("E-C0-UNDEFINED-FUNCTION"),
            7 => Some("E-C0-DUPLICATE-DEFINITION"),
            _ => None,
        };
        (
            "int spare(void) { return 0; }",
            format!("{prototype} int main(void) {{ {body} }} /* {index} */"),
            format!("int answer(void) {{ return {value}; }}"),
            error,
        )
    } else {
        let assertion = format!("if n != {value} {{ var zero int; zero = 1 / zero }}");
        let body = if edit == 8 {
            format!("var n int; {{ n := answer(); {assertion} }}")
        } else {
            format!("var n int = {call}; {assertion}")
        };
        let package = if edit == 9 { "other" } else { "main" };
        let error = match edit {
            1 | 3 | 7 => Some("E-GO0-BIND"),
            9 => Some("E-GO0-PACKAGE"),
            _ => None,
        };
        (
            "package main\nfunc spare() {}",
            format!("package main\nfunc main() {{ {body} }} // {index}\n"),
            format!("package {package}\nfunc answer() int {{ return {value} }}"),
            error,
        )
    };
    let mut files = Vec::new();
    let mut write = |name: &str, bytes: &str| {
        let path = format!("{name}.{extension}");
        fs::write(fixture.0.join(&path), bytes).unwrap();
        files.push(path);
    };
    write("anchor", anchor);
    write("main", &main);
    if edit == 6 {
        fs::remove_file(fixture.0.join(format!("moved.{extension}"))).unwrap();
    }
    if edit == 8 {
        fs::remove_file(fixture.0.join(format!("duplicate.{extension}"))).unwrap();
    }
    match edit {
        3 => fs::remove_file(fixture.0.join(format!("lib.{extension}"))).unwrap(),
        5 => {
            fs::rename(
                fixture.0.join(format!("lib.{extension}")),
                fixture.0.join(format!("moved.{extension}")),
            )
            .unwrap();
            files.push(format!("moved.{extension}"));
        }
        7 => {
            write("lib", &helper);
            write("duplicate", &helper);
        }
        _ => write("lib", &helper),
    }
    let input = ProjectInput::from_manifest(
        fixture.0.clone(),
        Manifest {
            language_profile: profile.to_owned(),
            target: "utiny-vm32-v1".to_owned(),
            files,
        },
    );
    (input, error)
}

fn plan(is_c0: bool, value: i32) -> VerificationPlan {
    serde_json::from_value(json!({
        "checks": [
            {"id":"frontend", "kind":"check", "required":true},
            {"id":"execute", "kind":"run", "required":true, "dependencies":["frontend"],
             "expected": if is_c0 { json!({"kind":"i32", "value":value}) } else { json!({"kind":"unit"}) }}
        ]
    })).unwrap()
}

fn assert_equal_results(mut incremental: Response, mut full: Response) {
    assert_eq!(incremental.operation, full.operation);
    assert_eq!(incremental.snapshot_id, full.snapshot_id);
    assert_eq!(incremental.status, full.status);
    assert_eq!(incremental.coverage, full.coverage);
    assert_eq!(
        serde_json::to_value(&incremental.diagnostics).unwrap(),
        serde_json::to_value(&full.diagnostics).unwrap()
    );
    for response in [&mut incremental, &mut full] {
        if let Some(fields) = response.result.as_object_mut() {
            fields.remove("reuse");
        }
    }
    assert_eq!(incremental.result, full.result, "{}", incremental.operation);
}

#[test]
fn test_inc_03_session_reuses_unchanged_bodies_until_declarations_change() {
    for (profile, main, helper) in [
        (
            "c0-safe/0.1",
            "int main(void) { return 1; }",
            "int helper(void) { return 2; }",
        ),
        (
            "go0/0.1",
            "package main\nfunc main() { var n int = 1 }",
            "package main\nfunc helper() int { return 2 }",
        ),
    ] {
        let fixture = Fixture::new();
        fs::write(fixture.0.join("helper"), helper).unwrap();
        let input = ProjectInput::from_manifest(
            fixture.0.clone(),
            Manifest {
                language_profile: profile.to_owned(),
                target: "utiny-vm32-v1".to_owned(),
                files: vec!["main".to_owned(), "helper".to_owned()],
            },
        );
        let session = Session::new();
        let full = Session::new().with_cache_mode(CacheMode::Full);
        for (source, hits) in [
            (main.to_owned(), 0),
            (main.replace('1', "17"), 1),
            (
                format!(
                    "{main}\n{}",
                    helper
                        .replace("helper", "added")
                        .replace("package main\n", "")
                ),
                0,
            ),
        ] {
            fs::write(fixture.0.join("main"), source).unwrap();
            for (request, stage) in [
                (Request::Check(input.clone()), "type_check"),
                (Request::Build(input.clone()), "lower"),
            ] {
                let actual = session.execute(request.clone());
                let forced = full.execute(request);
                assert_eq!(
                    actual.status,
                    Status::Ok,
                    "{profile}: {:?}",
                    actual.diagnostics
                );
                assert_eq!(
                    actual.result["reuse"]["bodies"]["hits"], hits,
                    "{profile} {stage}"
                );
                assert_eq!(forced.result["reuse"]["bodies"]["hits"], 0);
                if hits > 0 {
                    assert!(
                        actual.result["reuse"]["bodies"]["functions"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|item| {
                                item["file"] == "helper"
                                    && item["stage"] == stage
                                    && item["reason"] == "session_hit"
                            })
                    );
                }
                assert_equal_results(actual, forced);
            }
        }
    }
}

#[test]
fn test_inc_04_failed_analysis_does_not_publish_a_session_baseline() {
    for (profile, main, invalid, corrected) in [
        (
            "c0-safe/0.1",
            "int main(void) { return 1; }",
            "int helper(void) { return unknown; }",
            "int helper(void) { return 2; }",
        ),
        (
            "go0/0.1",
            "package main\nfunc main() {}",
            "package main\nfunc helper() int { return unknown }",
            "package main\nfunc helper() int { return 2 }",
        ),
    ] {
        let fixture = Fixture::new();
        fs::write(fixture.0.join("main"), main).unwrap();
        fs::write(fixture.0.join("helper"), invalid).unwrap();
        let input = ProjectInput::from_manifest(
            fixture.0.clone(),
            Manifest {
                language_profile: profile.to_owned(),
                target: "utiny-vm32-v1".to_owned(),
                files: vec!["main".to_owned(), "helper".to_owned()],
            },
        );
        let session = Session::new();
        for _ in 0..2 {
            let response = session.execute(Request::Check(input.clone()));
            assert_eq!(response.status, Status::Failed, "{profile}");
            assert_eq!(response.result["reuse"]["bodies"]["hits"], 0, "{profile}");
        }

        fs::write(fixture.0.join("helper"), corrected).unwrap();
        for hits in [0, 2] {
            let response = session.execute(Request::Check(input.clone()));
            assert_eq!(response.status, Status::Ok, "{profile}");
            assert_eq!(
                response.result["reuse"]["bodies"]["hits"], hits,
                "{profile}"
            );
        }
    }
}

#[test]
fn test_inc_05_warm_incremental_is_measurable_against_warm_full() {
    for (profile, extension, main_template, helper) in [
        (
            "c0-safe/0.1",
            "c0",
            "int helper(void); int main(void) {{ return {value} + helper(); }}",
            "int helper(void) { return 1; }",
        ),
        (
            "go0/0.1",
            "go0",
            "package main\nfunc main() {{ var n int = {value} }}\n",
            "package main\nfunc helper() int { return 1 }\n",
        ),
    ] {
        let fixture = Fixture::new();
        let file = format!("main.{extension}");
        let helper_file = format!("helper.{extension}");
        fs::write(fixture.0.join(&file), main_template.replace("{value}", "0")).unwrap();
        fs::write(fixture.0.join(&helper_file), helper).unwrap();
        let input = ProjectInput::from_manifest(
            fixture.0.clone(),
            Manifest {
                language_profile: profile.to_owned(),
                target: "utiny-vm32-v1".to_owned(),
                files: vec![file.clone(), helper_file],
            },
        );
        let incremental = Session::new();
        let full = Session::new().with_cache_mode(CacheMode::Full);
        assert_eq!(
            incremental.execute(Request::Check(input.clone())).status,
            Status::Ok
        );
        assert_eq!(
            full.execute(Request::Check(input.clone())).status,
            Status::Ok
        );
        let mut incremental_ns = 0u128;
        let mut full_ns = 0u128;
        for iteration in 0..30 {
            fs::write(
                fixture.0.join(&file),
                main_template.replace("{value}", &(iteration % 7).to_string()),
            )
            .unwrap();
            let start = Instant::now();
            let warm = incremental.execute(Request::Check(input.clone()));
            incremental_ns += start.elapsed().as_nanos();
            let start = Instant::now();
            let baseline = full.execute(Request::Check(input.clone()));
            full_ns += start.elapsed().as_nanos();
            assert_eq!(
                warm.status, baseline.status,
                "{profile} iteration {iteration}"
            );
            assert!(
                warm.result["reuse"]["hits"]
                    .as_u64()
                    .is_some_and(|hits| hits > 0),
                "{profile} iteration {iteration}: {:?}",
                warm.result["reuse"]
            );
        }
        eprintln!(
            "{profile}: warm_incremental_avg_ns={} warm_full_avg_ns={}",
            incremental_ns / 30,
            full_ns / 30
        );
    }
}

#[test]
fn test_inc_02_disk_entries_survive_new_sessions_and_corruption_recovers() {
    let fixture = Fixture::new();
    let cache = fixture.0.join("cache");
    fs::write(fixture.0.join("main.c"), "int main(void) { return 7; }").unwrap();
    let input = ProjectInput::from_manifest(
        fixture.0.clone(),
        Manifest {
            language_profile: "c0-safe/0.1".to_owned(),
            target: "utiny-vm32-v1".to_owned(),
            files: vec!["main.c".to_owned()],
        },
    );
    let check = || {
        Session::with_cache_dir(cache.clone())
            .execute(Request::CheckWithMode(input.clone(), CacheMode::Default))
    };
    let cold = check();
    assert_eq!(cold.result["reuse"]["hits"], 0);
    assert_eq!(check().result["reuse"]["hits"], 1);
    let path = fs::read_dir(&cache)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(path, b"{").unwrap();
    let recovered = check();
    assert_eq!(recovered.snapshot_id, cold.snapshot_id);
    assert_eq!(recovered.status, cold.status);
    assert_eq!(recovered.result["reuse"]["hits"], 0);
    assert_eq!(
        recovered.result["reuse"]["files"][0]["reason"],
        "invalid_entry"
    );
    assert_eq!(check().result["reuse"]["hits"], 1);
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "utiny-incremental-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

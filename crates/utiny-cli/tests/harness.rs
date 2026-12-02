use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

const TARGET: &str = "utiny-vm32-v1";
static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

struct Case {
    id: &'static str,
    language: &'static str,
    profile: &'static str,
    diagnostic: &'static str,
    explain_id: &'static str,
    faulty_text: &'static str,
    required_checks: &'static [&'static str],
}

const CASES: [Case; 2] = [
    Case {
        id: "TEST-HARNESS-01",
        language: "c0",
        profile: "c0-safe/0.1",
        diagnostic: "E-C0-DECLARATION",
        explain_id: "E-C0-DECLARATION",
        faulty_text: "scale",
        required_checks: &["frontend", "run-main"],
    },
    Case {
        id: "TEST-HARNESS-02",
        language: "go0",
        profile: "go0/0.1",
        diagnostic: "E-GO0-TYPE",
        explain_id: "type.argument",
        faulty_text: "false",
        required_checks: &["frontend", "run-main", "run-scale"],
    },
];

struct Fixture {
    root: PathBuf,
    source: String,
    corrected: String,
    helper: String,
}

impl Fixture {
    fn new(language: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let sequence = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "utiny-harness-{}-{nanos}-{sequence}",
            std::process::id(),
        ));
        fs::create_dir(&root).expect("create fresh fixture directory");
        let fixture = Self {
            root,
            source: format!("main.{language}"),
            corrected: format!("main.fixed.{language}"),
            helper: format!("helper.{language}"),
        };
        let template = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/harness")
            .join(language);
        for name in [
            "project.json",
            "verify.json",
            &fixture.source,
            &fixture.corrected,
            &fixture.helper,
        ] {
            fs::copy(template.join(name), fixture.root.join(name)).expect("copy fixture");
        }
        fixture
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn invoke(fixture: &Fixture, args: &[&str], operation: &str, exit: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_utiny"))
        .current_dir(&fixture.root)
        .args(["--format", "json"])
        .args(args)
        .output()
        .expect("invoke compiler CLI");
    assert_eq!(
        output.status.code(),
        Some(exit),
        "{args:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let response: Value =
        serde_json::from_slice(&output.stdout).expect("CLI must emit exactly one JSON response");
    assert_eq!(response["schema_version"], "utiny.response.v1");
    assert_eq!(response["operation"], operation);
    assert!(response["request_id"].as_str().is_some());
    assert!(response["compiler_identity"]["version"].as_str().is_some());
    assert!(response["coverage"].is_object());
    assert!(response["diagnostics"].is_array());
    response
}

fn verify(fixture: &Fixture, plan: &str, exit: i32) -> Value {
    invoke(
        fixture,
        &["verify", "--manifest", "project.json", "--plan", plan],
        "verify",
        exit,
    )
}

fn complete_evidence(report: &Value, snapshot: &str, required_ids: &[&str]) -> bool {
    let Some(checks) = report["checks"].as_array() else {
        return false;
    };
    report["overall_status"] == "complete_pass"
        && report["snapshot_id"] == snapshot
        && required_ids.iter().all(|id| {
            let Some(check) = checks.iter().find(|check| check["id"] == *id) else {
                return false;
            };
            check["required"] == true
                && check["status"] == "passed"
                && check["evidence_refs"].as_array().is_some_and(|refs| {
                    !refs.is_empty()
                        && refs.iter().all(|reference| {
                            reference.as_str().is_some_and(|reference| {
                                let observation = &report["evidence"][reference];
                                observation["snapshot_id"] == snapshot
                                    && observation["check_id"] == *id
                            })
                        })
                })
        })
}

// TEST-HARNESS-01 and TEST-HARNESS-02 execute through the public CLI.
fn execute_case(case: &Case, record: &mut Value) {
    let fixture = Fixture::new(case.language);
    let capabilities = invoke(
        &fixture,
        &[
            "capabilities",
            "--language-profile",
            case.profile,
            "--target",
            TARGET,
        ],
        "capabilities",
        0,
    );
    assert_eq!(capabilities["result"]["supported"], true);

    let inspect = invoke(
        &fixture,
        &["project", "inspect", "--manifest", "project.json"],
        "project.inspect",
        0,
    );
    assert_eq!(inspect["result"]["language_profile"], case.profile);
    assert_eq!(
        inspect["result"]["files"],
        json!([fixture.helper, fixture.source])
    );
    let original_snapshot = inspect["snapshot_id"]
        .as_str()
        .expect("inspection snapshot");
    record["snapshot_id"] = json!(original_snapshot);

    let failed = invoke(
        &fixture,
        &[
            "--cache-dir",
            "cache",
            "check",
            "--manifest",
            "project.json",
        ],
        "check",
        1,
    );
    record["initial_check"] = failed.clone();
    let diagnostic = &failed["diagnostics"][0];
    assert_eq!(failed["snapshot_id"], original_snapshot);
    assert_eq!(diagnostic["code"], case.diagnostic);
    let source = fs::read_to_string(fixture.root.join(&fixture.source)).unwrap();
    let start = source.find(case.faulty_text).expect("fixture fault text");
    assert_eq!(diagnostic["primary"]["file"], fixture.source);
    assert_eq!(diagnostic["primary"]["start"], start);
    assert_eq!(diagnostic["primary"]["end"], start + case.faulty_text.len());
    if case.language == "go0" {
        assert_eq!(diagnostic["constraint_id"], "type.call");
        assert_eq!(diagnostic["expected"], "int");
        assert_eq!(diagnostic["actual"], "bool");
        let helper = fs::read_to_string(fixture.root.join(&fixture.helper)).unwrap();
        let parameter_start = helper.find("number").expect("fixture parameter");
        assert_eq!(diagnostic["related"][0]["file"], fixture.helper);
        assert_eq!(diagnostic["related"][0]["start"], parameter_start);
        assert_eq!(
            diagnostic["related"][0]["end"],
            parameter_start + "number".len()
        );
    }

    let explain_id = diagnostic["explain_id"].as_str().unwrap_or(case.explain_id);
    let explanation = invoke(
        &fixture,
        &[
            "diagnostic",
            "explain",
            explain_id,
            "--language-profile",
            case.profile,
        ],
        "diagnostic.explain",
        0,
    );
    assert_eq!(explanation["result"]["explain_id"], explain_id);
    assert!(explanation["result"]["rule"].as_str().is_some());

    let baseline = Fixture::new(case.language);
    fs::copy(
        fixture.root.join(&fixture.corrected),
        fixture.root.join(&fixture.source),
    )
    .expect("apply repair in the external Harness");
    let check = invoke(
        &fixture,
        &[
            "--cache-dir",
            "cache",
            "check",
            "--manifest",
            "project.json",
        ],
        "check",
        0,
    );
    let snapshot = check["snapshot_id"]
        .as_str()
        .expect("repaired input snapshot");
    assert_ne!(snapshot, original_snapshot);
    record["snapshot_id"] = json!(snapshot);
    let full = invoke(
        &fixture,
        &[
            "--cache-dir",
            "cache",
            "check",
            "--manifest",
            "project.json",
            "--full",
        ],
        "check",
        0,
    );
    for key in ["snapshot_id", "status", "diagnostics"] {
        assert_eq!(check[key], full[key], "incremental parity for {key}");
    }
    assert_eq!(check["result"]["target"], full["result"]["target"]);
    assert_eq!(check["result"]["reuse"]["hits"], 1);
    assert_eq!(check["result"]["reuse"]["misses"], 1);
    assert_eq!(full["result"]["reuse"]["hits"], 0);
    record["incremental"] = json!({
        "reuse": check["result"]["reuse"],
        "full_reuse": full["result"]["reuse"],
    });

    let fixed_source = fs::read_to_string(fixture.root.join(&fixture.source)).unwrap();
    let call_byte = fixed_source.rfind("scale").expect("fixture call");
    let selector = format!("{}:{call_byte}", fixture.source);
    let calls = invoke(
        &fixture,
        &[
            "query",
            "calls",
            "--manifest",
            "project.json",
            "--at",
            &selector,
        ],
        "calls",
        0,
    );
    assert_eq!(calls["snapshot_id"], snapshot);
    let call = &calls["result"]["items"][0];
    assert_eq!(call["source"]["file"], fixture.source);
    assert_eq!(call["source"]["start"], call_byte);
    assert_eq!(call["caller"]["name"], "main");
    assert_eq!(call["callee"]["name"], "scale");

    let baseline_manifest = baseline.root.join("project.json");
    let impact = invoke(
        &fixture,
        &[
            "impact",
            "--manifest",
            "project.json",
            "--baseline-manifest",
            baseline_manifest.to_str().unwrap(),
            "--baseline-snapshot",
            original_snapshot,
        ],
        "impact",
        1,
    );
    assert_eq!(impact["status"], "partial");
    assert_eq!(impact["snapshot_id"], snapshot);
    assert_eq!(impact["result"]["baseline_snapshot_id"], original_snapshot);
    assert!(
        impact["result"]["unknown"]
            .as_array()
            .is_some_and(|unknown| !unknown.is_empty())
    );
    record["semantic"] = json!({"calls":calls["result"], "impact":impact["result"]});

    let artifact = "program.utir";
    let build = invoke(
        &fixture,
        &["build", "--manifest", "project.json", "--out", artifact],
        "build",
        0,
    );
    assert_eq!(build["snapshot_id"], snapshot);
    let digest = build["result"]["artifact_digest"]
        .as_str()
        .expect("artifact digest");
    let run = invoke(
        &fixture,
        &[
            "run",
            "--artifact",
            artifact,
            "--expect-snapshot",
            snapshot,
            "--expect-digest",
            digest,
        ],
        "run",
        0,
    );
    assert_eq!(run["snapshot_id"], snapshot);
    assert_eq!(run["result"]["artifact_digest"], digest);
    let expected = if case.language == "c0" {
        json!(256)
    } else {
        json!("unit")
    };
    assert_eq!(run["result"]["language_result"], expected);

    let verification = verify(&fixture, "verify.json", 0);
    let report = &verification["result"];
    record["verification"] = report.clone();
    assert_eq!(verification["snapshot_id"], snapshot);
    assert_eq!(report["schema_version"], "verification.v1");
    assert_eq!(report["language_profile"], case.profile);
    assert!(report["invocation"]["arguments_digest"].as_str().is_some());
    assert!(complete_evidence(report, snapshot, case.required_checks));
    if case.language == "go0" {
        assert_eq!(
            report["evidence"]["ev:run-scale"]["observation"]["actual"],
            json!({"kind": "i32", "value": 256}),
        );
    }

    let stale = invoke(
        &fixture,
        &[
            "run",
            "--artifact",
            artifact,
            "--expect-snapshot",
            original_snapshot,
        ],
        "run",
        2,
    );
    assert_eq!(stale["diagnostics"][0]["code"], "E-ARTIFACT-IDENTITY");
    assert!(stale["result"]["language_result"].is_null());

    record["status"] = json!("passed");
}

// TEST-HARNESS-04, TEST-METRIC-01, and TEST-METRIC-02 count each fixed script once.
#[test]
fn dual_language_harness_contract() {
    let scripts = CASES.each_ref().map(|case| {
        let mut record = json!({
            "language": case.language,
            "script_id": case.id,
            "snapshot_id": null,
            "status": "failed",
        });
        if let Err(failure) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            execute_case(case, &mut record);
        })) {
            let message = failure
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| failure.downcast_ref::<&str>().copied())
                .unwrap_or("harness assertion failed");
            record["failure"] = json!(message);
        }
        record
    });
    let passed = scripts
        .iter()
        .filter(|script| script["status"] == "passed")
        .count();
    let result =
        json!({"omtm": {"numerator": passed, "denominator": CASES.len()}, "scripts": scripts});
    println!("{result}");
    assert_eq!(passed, 2, "Harness contract failed: {result}");
}

// TEST-HARNESS-03 refuses incomplete, failed and stale verification evidence.
#[test]
fn incomplete_verification_does_not_count_toward_omtm() {
    let case = &CASES[0];
    let fixture = Fixture::new(case.language);
    let old = invoke(
        &fixture,
        &["project", "inspect", "--manifest", "project.json"],
        "project.inspect",
        0,
    );
    fs::copy(
        fixture.root.join(&fixture.corrected),
        fixture.root.join(&fixture.source),
    )
    .unwrap();
    let current = invoke(
        &fixture,
        &["check", "--manifest", "project.json"],
        "check",
        0,
    );
    let snapshot = current["snapshot_id"].as_str().unwrap();
    let mut plan: Value =
        serde_json::from_slice(&fs::read(fixture.root.join("verify.json")).unwrap()).unwrap();

    plan["checks"][1]["expected"]["value"] = json!(255);
    fs::write(
        fixture.root.join("active.json"),
        serde_json::to_vec(&plan).unwrap(),
    )
    .unwrap();
    let failed = verify(&fixture, "active.json", 1);
    assert_eq!(failed["result"]["overall_status"], "complete_fail");
    assert_eq!(
        failed["result"]["evidence"]["ev:run-main"]["observation"]["actual"]["value"],
        256
    );
    assert!(!complete_evidence(
        &failed["result"],
        snapshot,
        case.required_checks
    ));

    let checks = plan["checks"].as_array_mut().unwrap();
    checks.pop();
    fs::write(
        fixture.root.join("active.json"),
        serde_json::to_vec(&plan).unwrap(),
    )
    .unwrap();
    let incomplete = verify(&fixture, "active.json", 0);
    assert_eq!(incomplete["result"]["overall_status"], "complete_pass");
    assert!(!complete_evidence(
        &incomplete["result"],
        snapshot,
        case.required_checks
    ));

    plan["expect_snapshot"] = old["snapshot_id"].clone();
    fs::write(
        fixture.root.join("active.json"),
        serde_json::to_vec(&plan).unwrap(),
    )
    .unwrap();
    let stale = verify(&fixture, "active.json", 2);
    assert_eq!(stale["diagnostics"][0]["code"], "E-VERIFY-SNAPSHOT");
    assert_eq!(stale["result"]["checks"][0]["status"], "not_run");
    assert!(!complete_evidence(
        &stale["result"],
        snapshot,
        case.required_checks
    ));
}

// TEST-DIAG-02 permits a repair only for the diagnosed snapshot and source bytes.
#[test]
fn c0_semicolon_suggestion_is_bound_to_the_diagnosed_source() {
    let fixture = Fixture::new("c0");
    let path = fixture.root.join(&fixture.source);
    let source = "int main(void) { return 2 }";
    fs::write(&path, source).unwrap();
    let check = |exit| {
        invoke(
            &fixture,
            &["check", "--manifest", "project.json"],
            "check",
            exit,
        )
    };

    let failed = check(1);
    let diagnostic = &failed["diagnostics"][0];
    let suggestion = &diagnostic["suggestions"][0];
    assert_eq!(suggestion["snapshot_id"], failed["snapshot_id"]);
    assert_eq!(suggestion["applicability"], "machine_applicable");
    assert_eq!(
        suggestion["preconditions"],
        json!(["snapshot_matches", "original_digest_matches"]),
    );

    let edits = suggestion["edits"].as_array().expect("suggestion edits");
    assert_eq!(edits.len(), 1);
    let edit = &edits[0];
    assert_eq!(edit["file"], fixture.source);
    let insertion = source.find('}').unwrap();
    assert_eq!(edit["start"], insertion);
    assert_eq!(edit["end"], insertion);
    assert_eq!(
        edit["original_digest"],
        "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
    );
    assert_eq!(edit["replacement"], ";");

    let start = usize::try_from(edit["start"].as_u64().unwrap()).unwrap();
    let end = usize::try_from(edit["end"].as_u64().unwrap()).unwrap();
    let apply = |current_snapshot: &Value| {
        if *current_snapshot != suggestion["snapshot_id"] {
            return false;
        }
        let mut current = fs::read_to_string(&path).unwrap();
        assert!(current[start..end].is_empty());
        current.replace_range(start..end, edit["replacement"].as_str().unwrap());
        fs::write(&path, current).unwrap();
        true
    };

    let changed = format!("{source}\n");
    fs::write(&path, &changed).unwrap();
    assert!(!apply(&check(1)["snapshot_id"]));
    assert_eq!(fs::read_to_string(&path).unwrap(), changed);

    fs::write(&path, source).unwrap();
    assert!(apply(&check(1)["snapshot_id"]));
    assert_ne!(check(0)["snapshot_id"], suggestion["snapshot_id"]);
}

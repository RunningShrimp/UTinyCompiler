#![allow(dead_code)]

pub mod native_oracle;
pub mod native_testkit;

use native_oracle::{ScalarVal, run_compiled_program_native};
use serde_json::{Value, json};
use utiny_compiler::{CompiledProgram, Diagnostic, ProjectInput, Session};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Failed,
}

#[derive(Debug)]
pub struct TestResp {
    pub status: Status,
    pub snapshot_id: Option<String>,
    pub diagnostics: Vec<Diagnostic>,
    pub result: Value,
}

pub fn check_resp(session: &Session, input: &ProjectInput) -> TestResp {
    let outcome = session.check(input);
    TestResp {
        status: if outcome.ok {
            Status::Ok
        } else {
            Status::Failed
        },
        snapshot_id: outcome.snapshot_id,
        diagnostics: outcome.diagnostics,
        result: Value::Null,
    }
}

pub fn build_resp(session: &Session, input: &ProjectInput) -> TestResp {
    match session.build(input) {
        Ok(built) => {
            let (tt_digest, agg_digest) = match &built.program {
                CompiledProgram::V2(ir) => (
                    Some(ir.program().type_table.digest()),
                    Some(ir.program().type_table.aggregate_layout_digest()),
                ),
                CompiledProgram::V3 { .. } => (None, None),
                CompiledProgram::Mixed { v2, .. } => (
                    Some(v2.program().type_table.digest()),
                    Some(v2.program().type_table.aggregate_layout_digest()),
                ),
                CompiledProgram::Bridge { .. } => (None, None),
            };
            let (lang_res, stdout, stderr) =
                match run_compiled_program_native(&built.program, None, &[], true) {
                    Ok(exec) => (
                        scalar_values_to_json(&exec.values),
                        String::from_utf8_lossy(&exec.stdout).into_owned(),
                        String::from_utf8_lossy(&exec.stderr).into_owned(),
                    ),
                    Err(d) => {
                        return TestResp {
                            status: Status::Failed,
                            snapshot_id: Some(built.snapshot_id),
                            diagnostics: vec![*d],
                            result: Value::Null,
                        };
                    }
                };
            TestResp {
                status: Status::Ok,
                snapshot_id: Some(built.snapshot_id),
                diagnostics: built.warnings,
                result: json!({
                    "artifact_format": built.artifact_format,
                    "target": built.target,
                    "type_table_digest": tt_digest,
                    "aggregate_layout_digest": agg_digest,
                    "language_result": lang_res,
                    "stdout": stdout,
                    "stderr": stderr,
                    "reuse": serde_json::to_value(&built.reuse).unwrap_or(Value::Null),
                }),
            }
        }
        Err(report) => TestResp {
            status: Status::Failed,
            snapshot_id: None,
            diagnostics: report.diagnostics,
            result: Value::Null,
        },
    }
}

pub fn graph_resp(session: &Session, input: &ProjectInput) -> TestResp {
    match session.graph(input) {
        Ok(g) => {
            let mut val = serde_json::to_value(&g).expect("graph json");
            if let Some(obj) = val.as_object_mut() {
                obj.insert("dot".to_owned(), json!(g.to_dot()));
            }
            TestResp {
                status: Status::Ok,
                snapshot_id: None,
                diagnostics: Vec::new(),
                result: val,
            }
        }
        Err(report) => TestResp {
            status: Status::Failed,
            snapshot_id: None,
            diagnostics: report.diagnostics,
            result: Value::Null,
        },
    }
}

pub fn scalar_values_to_json(vals: &[ScalarVal]) -> Value {
    match vals {
        [] => Value::Null,
        [v] => v.to_json(),
        many => Value::Array(many.iter().map(ScalarVal::to_json).collect()),
    }
}

pub fn run_v2_test_plan(input: &ProjectInput, plan: Value) -> TestResp {
    let session = Session::new();
    let built = match session.build(input) {
        Ok(b) => b,
        Err(report) => {
            return TestResp {
                status: Status::Failed,
                snapshot_id: None,
                diagnostics: report.diagnostics,
                result: Value::Null,
            };
        }
    };

    let checks = plan["checks"].as_array().expect("checks array");
    for c in checks {
        if c["kind"].as_str() != Some("run") {
            continue;
        }
        let id = c["id"].as_str().unwrap_or("<unnamed>");
        let entry = c.get("entry").and_then(Value::as_str);
        let args: Vec<ScalarVal> = c
            .get("args")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(ScalarVal::from_json).collect())
            .unwrap_or_default();
        let expected = &c["expected"];
        let exp_kind = expected["kind"].as_str().expect("expected kind");

        let run_res = run_compiled_program_native(&built.program, entry, &args, true);

        if exp_kind == "fault" {
            let expected_code = expected["code"].as_str().expect("fault code");
            match run_res {
                Err(diag) => {
                    assert_eq!(
                        diag.code, expected_code,
                        "check `{id}` fault mismatch: got {:?}",
                        diag
                    );
                }
                Ok(exec) => panic!(
                    "check `{id}` expected fault {expected_code}, got ok {:?}",
                    exec.values
                ),
            }
        } else {
            let exec =
                run_res.unwrap_or_else(|e| panic!("check `{id}` failed unexpectedly: {e:?}"));
            if exp_kind == "unit" {
                assert!(
                    exec.values.is_empty(),
                    "check `{id}` expected unit, got {:?}",
                    exec.values
                );
            } else {
                assert_eq!(
                    exec.values.len(),
                    1,
                    "check `{id}` expected 1 return value, got {:?}",
                    exec.values
                );
                let actual = exec.values[0].to_json();
                assert_eq!(
                    actual, *expected,
                    "check `{id}` value mismatch: actual={actual} expected={expected}"
                );
            }
        }
    }

    TestResp {
        status: Status::Ok,
        snapshot_id: Some(built.snapshot_id),
        diagnostics: built.warnings,
        result: json!({ "overall_status": "complete_pass" }),
    }
}

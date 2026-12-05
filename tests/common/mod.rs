#![allow(dead_code)]

pub mod lir_corpus;
pub mod lir_interp;
pub mod lir_testkit;
pub mod native_testkit;

use serde_json::{Value, json};
use utiny_compiler::ir::v2::types::IntWidth;
use utiny_compiler::ir::v2::vm::{RunLimitsV2, VmValue};
use utiny_compiler::{CompiledProgram, Diagnostic, ProjectInput, RunOutput, Session};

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
                CompiledProgram::V1(_) => (None, None),
            };
            let (lang_res, stdout, stderr) =
                match built.program.execute_entry(RunLimitsV2::default()) {
                    Ok(RunOutput::V1(utiny_compiler::vm::RunOutcome::I32(v))) => {
                        (json!(v), String::new(), String::new())
                    }
                    Ok(RunOutput::V1(utiny_compiler::vm::RunOutcome::Unit)) => {
                        (Value::Null, String::new(), String::new())
                    }
                    Ok(RunOutput::V2(exec)) => (
                        vm_values_to_json(&exec.values),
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

pub fn vm_values_to_json(vals: &[VmValue]) -> Value {
    match vals {
        [] => Value::Null,
        [v] => vm_value_to_json(v),
        many => Value::Array(many.iter().map(vm_value_to_json).collect()),
    }
}

pub fn vm_value_to_json(v: &VmValue) -> Value {
    match v {
        VmValue::Bool { value } => json!({"kind": "bool", "value": value}),
        VmValue::Int {
            width,
            signed,
            bits,
        } => match (*width, *signed) {
            (IntWidth::I8, true) => json!({"kind": "i8", "value": *bits as i8}),
            (IntWidth::I16, true) => json!({"kind": "i16", "value": *bits as i16}),
            (IntWidth::I32, true) => json!({"kind": "i32", "value": *bits as i32}),
            (IntWidth::I64, true) => json!({"kind": "i64", "value": *bits as i64}),
            (IntWidth::I8, false) => json!({"kind": "u8", "value": *bits as u8}),
            (IntWidth::I16, false) => json!({"kind": "u16", "value": *bits as u16}),
            (IntWidth::I32, false) => json!({"kind": "u32", "value": *bits as u32}),
            (IntWidth::I64, false) => json!({"kind": "u64", "value": *bits}),
        },
        VmValue::Float32 { bits } => json!({"kind": "f32", "bits": bits}),
        VmValue::Float64 { bits } => json!({"kind": "f64", "bits": bits}),
        VmValue::Complex64 { re_bits, im_bits } => {
            json!({"kind": "complex64", "re_bits": re_bits, "im_bits": im_bits})
        }
        VmValue::Complex128 { re_bits, im_bits } => {
            json!({"kind": "complex128", "re_bits": re_bits, "im_bits": im_bits})
        }
        other => json!(format!("{other:?}")),
    }
}

fn json_to_vm_value(v: &Value) -> VmValue {
    match v["kind"].as_str().expect("arg kind") {
        "bool" => VmValue::Bool {
            value: v["value"].as_bool().expect("bool value"),
        },
        "i8" => VmValue::Int {
            width: IntWidth::I8,
            signed: true,
            bits: (v["value"].as_i64().expect("i8") as i8 as u8) as u64,
        },
        "i16" => VmValue::Int {
            width: IntWidth::I16,
            signed: true,
            bits: (v["value"].as_i64().expect("i16") as i16 as u16) as u64,
        },
        "i32" => VmValue::Int {
            width: IntWidth::I32,
            signed: true,
            bits: (v["value"].as_i64().expect("i32") as i32 as u32) as u64,
        },
        "i64" => VmValue::Int {
            width: IntWidth::I64,
            signed: true,
            bits: v["value"].as_i64().expect("i64") as u64,
        },
        "u8" => VmValue::Int {
            width: IntWidth::I8,
            signed: false,
            bits: v["value"].as_u64().expect("u8") & 0xff,
        },
        "u16" => VmValue::Int {
            width: IntWidth::I16,
            signed: false,
            bits: v["value"].as_u64().expect("u16") & 0xffff,
        },
        "u32" => VmValue::Int {
            width: IntWidth::I32,
            signed: false,
            bits: v["value"].as_u64().expect("u32") & 0xffff_ffff,
        },
        "u64" => VmValue::Int {
            width: IntWidth::I64,
            signed: false,
            bits: v["value"].as_u64().expect("u64"),
        },
        "f32" => VmValue::Float32 {
            bits: v["bits"].as_u64().expect("f32 bits") as u32,
        },
        "f64" => VmValue::Float64 {
            bits: v["bits"].as_u64().expect("f64 bits"),
        },
        "complex64" => VmValue::Complex64 {
            re_bits: v["re_bits"].as_u64().expect("re_bits") as u32,
            im_bits: v["im_bits"].as_u64().expect("im_bits") as u32,
        },
        "complex128" => VmValue::Complex128 {
            re_bits: v["re_bits"].as_u64().expect("re_bits"),
            im_bits: v["im_bits"].as_u64().expect("im_bits"),
        },
        other => panic!("unsupported test arg kind: {other}"),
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
        let args: Vec<VmValue> = c
            .get("args")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(json_to_vm_value).collect())
            .unwrap_or_default();
        let expected = &c["expected"];
        let exp_kind = expected["kind"].as_str().expect("expected kind");

        let run_res = match entry {
            Some(name) => built
                .program
                .execute_v2_function(name, &args, RunLimitsV2::default()),
            None => built
                .program
                .execute_entry(RunLimitsV2::default())
                .map(|out| match out {
                    RunOutput::V2(exec) => exec,
                    RunOutput::V1(_) => panic!("expected v2 output"),
                }),
        };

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
                let actual = vm_value_to_json(&exec.values[0]);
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

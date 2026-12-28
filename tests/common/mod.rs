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
                if matches!(&built.program, CompiledProgram::Bridge { .. }) {
                    static BRIDGE_SEQ: std::sync::atomic::AtomicU64 =
                        std::sync::atomic::AtomicU64::new(1);
                    let tmp_dir = std::env::temp_dir().join(format!(
                        "utiny-test-bridge-run-{}-{}",
                        std::process::id(),
                        BRIDGE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                    ));
                    let _ = std::fs::create_dir_all(&tmp_dir);
                    let tmp_exe = tmp_dir.join("app.bin");
                    let req = utiny_driver::artifact_io::NativeBuildRequest {
                        emit: utiny_backend::spi::EmitKind::Executable,
                        cache_dir: Some(tmp_dir.join(".cache")),
                        ..utiny_driver::artifact_io::NativeBuildRequest::default()
                    };
                    let res = match session.build_native_artifact(input, &tmp_exe, &req) {
                        Ok(_) => match std::process::Command::new(&tmp_exe).output() {
                            Ok(out) => {
                                let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
                                let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
                                if out.status.success() {
                                    Ok((Value::Null, stdout, stderr))
                                } else {
                                    let mut d = Diagnostic::project_config(
                                        "E-NATIVE-RUN-FAILED",
                                        format!(
                                            "bridge binary exited with status {}: {stderr}",
                                            out.status
                                        ),
                                        "inspect program stderr/stdout",
                                    );
                                    d.category = "runtime_fault".to_owned();
                                    d.stage = "execute".to_owned();
                                    Err(d)
                                }
                            }
                            Err(e) => Err(Diagnostic::project_config(
                                "E-NATIVE-RUN-FAILED",
                                format!("failed to execute bridge binary: {e}"),
                                "check temporary directory permissions",
                            )),
                        },
                        Err(report) => Err(Box::new(
                            report.diagnostics.into_iter().next().unwrap_or_else(|| {
                                *Diagnostic::project_config(
                                    "E-NATIVE-BUILD-FAILED",
                                    "bridge native build failed",
                                    "inspect diagnostics",
                                )
                            }),
                        )),
                    };
                    let _ = std::fs::remove_dir_all(&tmp_dir);
                    match res {
                        Ok(v) => v,
                        Err(d) => {
                            return TestResp {
                                status: Status::Failed,
                                snapshot_id: Some(built.snapshot_id),
                                diagnostics: vec![*d],
                                result: Value::Null,
                            };
                        }
                    }
                } else {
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

    if matches!(&built.program, CompiledProgram::Bridge { .. }) {
        return run_go_bridge_test_plan(&session, input, &built, plan);
    }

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

fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == ".git" || name == ".utiny" || name == "target" {
            continue;
        }
        let from = entry.path();
        let to = dst.join(&name);
        let ft = entry.file_type()?;
        if ft.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if ft.is_file() {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

fn go_arg_literal(v: &ScalarVal) -> String {
    match *v {
        ScalarVal::Bool(b) => b.to_string(),
        ScalarVal::Int {
            width,
            signed,
            bits,
        } => match (width, signed) {
            (utiny_ir::v2::types::IntWidth::I8, true) => (bits as i8).to_string(),
            (utiny_ir::v2::types::IntWidth::I16, true) => (bits as i16).to_string(),
            (utiny_ir::v2::types::IntWidth::I32, true) => (bits as i32).to_string(),
            (utiny_ir::v2::types::IntWidth::I64, true) => (bits as i64).to_string(),
            (utiny_ir::v2::types::IntWidth::I8, false) => (bits as u8).to_string(),
            (utiny_ir::v2::types::IntWidth::I16, false) => (bits as u16).to_string(),
            (utiny_ir::v2::types::IntWidth::I32, false) => (bits as u32).to_string(),
            (utiny_ir::v2::types::IntWidth::I64, false) => bits.to_string(),
        },
        ScalarVal::Float32(bits) => format!("math.Float32frombits(uint32({bits}))"),
        ScalarVal::Float64(bits) => format!("math.Float64frombits(uint64({bits}))"),
        ScalarVal::Complex64 { re_bits, im_bits } => format!(
            "complex(math.Float32frombits(uint32({re_bits})), math.Float32frombits(uint32({im_bits})))"
        ),
        ScalarVal::Complex128 { re_bits, im_bits } => format!(
            "complex(math.Float64frombits(uint64({re_bits})), math.Float64frombits(uint64({im_bits})))"
        ),
    }
}

fn go_expected_fault_substrings(code: &str) -> &'static [&'static str] {
    match code {
        "E-TRAP-NULL-DEREF" | "E-TRAP-NULL-CALL" | "E-TRAP-NIL-INTERFACE" => {
            &["nil pointer dereference", "close of nil channel"]
        }
        "E-TRAP-SLICE-BOUNDS" | "E-TRAP-ARRAY-BOUNDS" => {
            &["index out of range", "slice bounds out of range"]
        }
        "E-TRAP-DEADLOCK" => &["all goroutines are asleep - deadlock!"],
        "E-TRAP-SEND-CLOSED-CHAN" => &["send on closed channel"],
        "E-TRAP-CLOSE-CLOSED-CHAN" => &["close of closed channel"],
        "E-TRAP-NIL-MAP-WRITE" => &["assignment to entry in nil map"],
        "E-TRAP-TYPE-ASSERT" => &["interface conversion:"],
        "E-TRAP-SHIFT" => &["negative shift amount"],
        "E-TRAP-DIVIDE-BY-ZERO" => &["integer divide by zero"],
        _ => &["panic:", "fatal error:"],
    }
}

fn rename_go_main_fn(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len() + 32);
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            let start = i;
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            out.push_str(&src[start..i]);
            continue;
        }
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            out.push_str(&src[start..i]);
            continue;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let quote = bytes[i];
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push_str(&src[start..i]);
            continue;
        }
        if bytes[i] == b'`' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] != b'`' {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
            out.push_str(&src[start..i]);
            continue;
        }
        if src[i..].starts_with("func main(") {
            let prev_ident =
                i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            if !prev_ident {
                out.push_str("func _utiny_orig_main(");
                i += "func main(".len();
                continue;
            }
        }
        let ch = src[i..].chars().next().expect("utf8 char");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn run_go_bridge_test_plan(
    session: &Session,
    input: &ProjectInput,
    built: &utiny_compiler::BuildOutcome,
    plan: Value,
) -> TestResp {
    static PLAN_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let checks = plan["checks"].as_array().expect("checks array");
    let run_checks: Vec<&Value> = checks
        .iter()
        .filter(|c| c["kind"].as_str() == Some("run"))
        .collect();
    if run_checks.is_empty() {
        return TestResp {
            status: Status::Ok,
            snapshot_id: Some(built.snapshot_id.clone()),
            diagnostics: built.warnings.clone(),
            result: json!({ "overall_status": "complete_pass" }),
        };
    }

    let tmp_dir = std::env::temp_dir().join(format!(
        "utiny-go-plan-{}-{}",
        std::process::id(),
        PLAN_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    copy_dir_recursive(&input.root, &tmp_dir).expect("stage go plan dir");

    let mut harness_input = input.clone();
    harness_input.root = tmp_dir.clone();

    let entry_mod_idx = harness_input.workspace.as_ref().and_then(|ws| {
        if let Some(entry_id) = ws.entry_module.as_deref() {
            if let Some(idx) = ws.modules.iter().position(|m| m.id == entry_id) {
                return Some(idx);
            }
        }
        ws.modules
            .iter()
            .position(|m| {
                m.files.iter().any(|rel| {
                    rel.ends_with(".go")
                        && std::fs::read_to_string(tmp_dir.join(rel))
                            .is_ok_and(|s| s.lines().any(|l| l.trim() == "package main"))
                })
            })
            .or((!ws.modules.is_empty()).then_some(0))
    });
    let entry_dir_rel = harness_input
        .workspace
        .as_ref()
        .zip(entry_mod_idx)
        .and_then(|(ws, idx)| ws.modules[idx].dir.clone())
        .unwrap_or_default();
    let entry_dir = if entry_dir_rel.is_empty() {
        tmp_dir.clone()
    } else {
        tmp_dir.join(&entry_dir_rel)
    };
    let _ = std::fs::create_dir_all(&entry_dir);

    let entry_files: Vec<String> =
        if let (Some(ws), Some(idx)) = (&harness_input.workspace, entry_mod_idx) {
            ws.modules[idx].files.clone()
        } else {
            harness_input.manifest.files.clone()
        };

    for rel in &entry_files {
        if !rel.ends_with(".go") {
            continue;
        }
        let full = tmp_dir.join(rel);
        if let Ok(content) = std::fs::read_to_string(&full) {
            let renamed = rename_go_main_fn(&content);
            if renamed != content {
                std::fs::write(&full, renamed).expect("rewrite func main");
            }
        }
    }

    let mut src = String::from(
        "package main\n\nimport (\n\t\"fmt\"\n\t\"math\"\n\t\"os\"\n)\n\n\
         var _ = math.Float32bits\nvar _ = fmt.Fprintf\n\nfunc main() {\n\tif len(os.Args) < 2 { os.Exit(2) }\n\tswitch os.Args[1] {\n",
    );
    for c in &run_checks {
        let id = c["id"].as_str().unwrap_or("<unnamed>");
        let raw_entry = c.get("entry").and_then(Value::as_str).unwrap_or("main");
        let fn_name = if raw_entry == "main" {
            "_utiny_orig_main"
        } else {
            raw_entry
        };
        let args_str = c
            .get("args")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|v| go_arg_literal(&ScalarVal::from_json(v)))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let expected = &c["expected"];
        let exp_kind = expected["kind"].as_str().expect("expected kind");
        let id_esc = serde_json::to_string(id).expect("json string");
        src.push_str(&format!("\tcase {id_esc}:\n"));
        match exp_kind {
            "unit" | "fault" => {
                src.push_str(&format!("\t\t{fn_name}({args_str})\n"));
            }
            "bool" => {
                let want = expected["value"].as_bool().expect("bool");
                src.push_str(&format!(
                    "\t\t_got := {fn_name}({args_str})\n\t\tif _got != {want} {{ fmt.Fprintf(os.Stderr, \"got=%v want={want}\\n\", _got); os.Exit(3) }}\n"
                ));
            }
            "i8" | "i16" | "i32" | "i64" => {
                let want = expected["value"].as_i64().expect("signed int");
                src.push_str(&format!(
                    "\t\t_got := int64({fn_name}({args_str}))\n\t\tif _got != {want} {{ fmt.Fprintf(os.Stderr, \"got=%v want={want}\\n\", _got); os.Exit(3) }}\n"
                ));
            }
            "u8" | "u16" | "u32" | "u64" => {
                let want = expected["value"].as_u64().expect("unsigned int");
                src.push_str(&format!(
                    "\t\t_got := uint64({fn_name}({args_str}))\n\t\tif _got != {want} {{ fmt.Fprintf(os.Stderr, \"got=%v want={want}\\n\", _got); os.Exit(3) }}\n"
                ));
            }
            "f32" => {
                let bits = expected["bits"].as_u64().expect("f32 bits") as u32;
                src.push_str(&format!(
                    "\t\t_got := math.Float32bits(float32({fn_name}({args_str})))\n\t\tif _got != uint32({bits}) {{ fmt.Fprintf(os.Stderr, \"got_bits=%d want_bits={bits}\\n\", _got); os.Exit(3) }}\n"
                ));
            }
            "f64" => {
                let bits = expected["bits"].as_u64().expect("f64 bits");
                src.push_str(&format!(
                    "\t\t_got := math.Float64bits(float64({fn_name}({args_str})))\n\t\tif _got != uint64({bits}) {{ fmt.Fprintf(os.Stderr, \"got_bits=%d want_bits={bits}\\n\", _got); os.Exit(3) }}\n"
                ));
            }
            "complex64" => {
                let re = expected["re_bits"].as_u64().expect("re_bits") as u32;
                let im = expected["im_bits"].as_u64().expect("im_bits") as u32;
                src.push_str(&format!(
                    "\t\t_got := complex64({fn_name}({args_str}))\n\t\t_gr, _gi := math.Float32bits(real(_got)), math.Float32bits(imag(_got))\n\t\tif _gr != uint32({re}) || _gi != uint32({im}) {{ fmt.Fprintf(os.Stderr, \"got=(%d,%d) want=({re},{im})\\n\", _gr, _gi); os.Exit(3) }}\n"
                ));
            }
            "complex128" => {
                let re = expected["re_bits"].as_u64().expect("re_bits");
                let im = expected["im_bits"].as_u64().expect("im_bits");
                src.push_str(&format!(
                    "\t\t_got := complex128({fn_name}({args_str}))\n\t\t_gr, _gi := math.Float64bits(real(_got)), math.Float64bits(imag(_got))\n\t\tif _gr != uint64({re}) || _gi != uint64({im}) {{ fmt.Fprintf(os.Stderr, \"got=(%d,%d) want=({re},{im})\\n\", _gr, _gi); os.Exit(3) }}\n"
                ));
            }
            other => panic!("unsupported expected kind in Go plan harness: {other}"),
        }
    }
    src.push_str("\tdefault:\n\t\tos.Exit(4)\n\t}\n}\n");

    let harness_rel = if entry_dir_rel.is_empty() || entry_dir_rel == "." {
        "utiny_plan_harness.go".to_owned()
    } else {
        format!("{entry_dir_rel}/utiny_plan_harness.go")
    };
    std::fs::write(tmp_dir.join(&harness_rel), &src).expect("write utiny_plan_harness.go");
    if let (Some(ws), Some(idx)) = (harness_input.workspace.as_mut(), entry_mod_idx) {
        ws.modules[idx].files.push(harness_rel.clone());
    }
    harness_input.manifest.files.push(harness_rel);

    let exe = tmp_dir.join("plan.bin");
    let req = utiny_driver::artifact_io::NativeBuildRequest {
        emit: utiny_backend::spi::EmitKind::Executable,
        cache_dir: Some(tmp_dir.join(".cache")),
        ..utiny_driver::artifact_io::NativeBuildRequest::default()
    };
    let build_res = session.build_native_artifact(&harness_input, &exe, &req);
    if let Err(report) = build_res {
        let _ = std::fs::remove_dir_all(&tmp_dir);
        return TestResp {
            status: Status::Failed,
            snapshot_id: Some(built.snapshot_id.clone()),
            diagnostics: report.diagnostics,
            result: Value::Null,
        };
    }

    for c in &run_checks {
        let id = c["id"].as_str().unwrap_or("<unnamed>");
        let expected = &c["expected"];
        let exp_kind = expected["kind"].as_str().expect("expected kind");
        let out = std::process::Command::new(&exe)
            .arg(id)
            .output()
            .expect("run go plan binary");
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        if exp_kind == "fault" {
            let expected_code = expected["code"].as_str().expect("fault code");
            if out.status.success() {
                let _ = std::fs::remove_dir_all(&tmp_dir);
                panic!(
                    "check `{id}` expected fault {expected_code}, got exit 0 (stdout={stdout:?})"
                );
            }
            let needles = go_expected_fault_substrings(expected_code);
            if !needles.iter().any(|n| stderr.contains(n)) {
                let _ = std::fs::remove_dir_all(&tmp_dir);
                panic!(
                    "check `{id}` fault {expected_code} stderr mismatch: status={} stderr={stderr:?}",
                    out.status
                );
            }
        } else if !out.status.success() {
            let _ = std::fs::remove_dir_all(&tmp_dir);
            panic!(
                "check `{id}` failed unexpectedly: status={} stdout={stdout:?} stderr={stderr:?}",
                out.status
            );
        }
    }

    let _ = std::fs::remove_dir_all(&tmp_dir);
    TestResp {
        status: Status::Ok,
        snapshot_id: Some(built.snapshot_id.clone()),
        diagnostics: built.warnings.clone(),
        result: json!({ "overall_status": "complete_pass" }),
    }
}

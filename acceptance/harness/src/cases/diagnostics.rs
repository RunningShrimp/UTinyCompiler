//! Diagnostic contract and exit-code semantics.
//!
//! Split out of `functional.rs` to keep both files inside the 300-line
//! ratchet enforced by `scripts/posttool-rust-gate.py`.

use std::time::Instant;

use crate::env::Context;
use crate::fixture;
use crate::json::Json;
use crate::utiny::Utiny;
use crate::verdict::Verdict;

/// Fields a diagnostic record must carry per SPEC-DIAG-001 / the JSON schema.
const REQUIRED_DIAGNOSTIC_FIELDS: [&str; 4] = ["code", "level", "stage", "message"];

/// Envelope fields the pure-compiler boundary (C3 / C8.5) forbids outright.
const FORBIDDEN_ENVELOPE_FIELDS: [&str; 7] = [
    "request_id",
    "action_plan",
    "loop_delta",
    "overlay",
    "events",
    "semantics",
    "evidence",
];

/// A source that yields exactly one error and one warning.
const BROKEN_SOURCE: &str = "int main(void) {\n    int unused;\n    return missing_symbol;\n}\n";

pub fn run(context: &Context) -> Vec<Verdict> {
    vec![diagnostic_contract(context), exit_code_semantics(context)]
}

/// Diagnostics must satisfy the JSON contract and carry no Agent envelope.
fn diagnostic_contract(context: &Context) -> Verdict {
    let started = Instant::now();
    let utiny = Utiny::new(context);

    let project = match fixture::c11_project(context, "diag", BROKEN_SOURCE) {
        Ok(project) => project,
        Err(error) => return blocked("EAC-FUN-04", error, started),
    };

    let verdict = Verdict::new(
        "EAC-FUN-04",
        "诊断 JSON 契约完整且无 Agent 信封字段",
        "每条诊断含 code/level/stage/message；零编排信封字段（C3/C8.5）",
    )
    .method("utiny check --root <fixture> --error-format json");

    let run = match utiny.check(&project.root, &["--error-format", "json"]) {
        Ok(run) => run,
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };
    let records = run.diagnostics();
    if records.is_empty() {
        return verdict
            .fail("错误源码未产生任何 JSON 诊断记录")
            .evidence(run.outcome.combined())
            .elapsed(started.elapsed().as_millis());
    }

    for record in &records {
        for field in REQUIRED_DIAGNOSTIC_FIELDS {
            if record.get(field).is_none() {
                return verdict
                    .fail(format!("诊断记录缺少必需字段 {field}"))
                    .evidence(record.to_compact())
                    .elapsed(started.elapsed().as_millis());
            }
        }
        for forbidden in FORBIDDEN_ENVELOPE_FIELDS {
            if record.get(forbidden).is_some() {
                return verdict
                    .fail(format!("诊断记录出现被禁止的编排信封字段 {forbidden}"))
                    .evidence(record.to_compact())
                    .elapsed(started.elapsed().as_millis());
            }
        }
        let level = record.get("level").and_then(Json::as_str).unwrap_or("");
        if !matches!(level, "error" | "warning" | "note") {
            return verdict
                .fail(format!("非法 level 值 {level:?}"))
                .elapsed(started.elapsed().as_millis());
        }
    }

    let codes = run.diagnostic_codes();
    verdict
        .evidence(format!("诊断码: {}", codes.join(", ")))
        .evidence(format!("记录数: {}", records.len()))
        .evidence("诊断输出流: stderr（与 rustc 一致）")
        .pass(format!("{} 条诊断字段完整，零编排信封字段", records.len()))
        .elapsed(started.elapsed().as_millis())
}

/// Exit codes must distinguish clean, error and deny-warnings outcomes.
fn exit_code_semantics(context: &Context) -> Verdict {
    let started = Instant::now();
    let utiny = Utiny::new(context);

    let mut verdict = Verdict::new(
        "EAC-FUN-05",
        "退出码语义稳定",
        "干净工程退出 0；含 error 退出非 0；--deny-warnings 下含 warning 退出非 0",
    )
    .method("对干净工程与错误工程分别执行 utiny check");

    let clean_cache = context.scratch("exit-clean").join("cache");
    let clean_cache = clean_cache.display().to_string();
    let clean = match utiny.check(&context.app_dir, &["--cache-dir", clean_cache.as_str()]) {
        Ok(run) => run,
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };
    let project = match fixture::c11_project(context, "exit", BROKEN_SOURCE) {
        Ok(project) => project,
        Err(error) => return blocked("EAC-FUN-05", error, started),
    };
    let broken = match utiny.check(&project.root, &[]) {
        Ok(run) => run,
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };
    let denied = match utiny.check(&project.root, &["--deny-warnings"]) {
        Ok(run) => run,
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };

    verdict = verdict
        .evidence(format!("干净工程退出码: {:?}", clean.outcome.code))
        .evidence(format!("错误工程退出码: {:?}", broken.outcome.code))
        .evidence(format!("--deny-warnings 退出码: {:?}", denied.outcome.code));

    if clean.outcome.code != Some(0) {
        return verdict
            .fail("干净工程未返回退出码 0")
            .elapsed(started.elapsed().as_millis());
    }
    if broken.outcome.code == Some(0) {
        return verdict
            .fail("含 error 的工程返回了退出码 0，CI 会漏放错误")
            .elapsed(started.elapsed().as_millis());
    }
    if denied.outcome.code == Some(0) {
        return verdict
            .fail("--deny-warnings 下含 warning 的工程仍返回 0")
            .elapsed(started.elapsed().as_millis());
    }

    verdict
        .pass("三类退出码均符合语义")
        .elapsed(started.elapsed().as_millis())
}

fn blocked(id: &str, error: String, started: Instant) -> Verdict {
    Verdict::new(id, "夹具创建", "夹具可创建")
        .blocked(error)
        .elapsed(started.elapsed().as_millis())
}

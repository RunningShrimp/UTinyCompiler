use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_core::project::ProjectInput;
use utiny_core::source::{Snapshot, digest_bytes};
use utiny_ir::vm::{DEFAULT_MAX_FRAMES, RunLimits, RuntimeValue, execute_function};
use utiny_ir::{Terminator, VerifiedIr};

use crate::{BUILD_ID, Response, Session, Status, analyze_snapshot, verify_program};

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationPlan {
    #[serde(default)]
    expect_snapshot: Option<String>,
    checks: Vec<Check>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct Check {
    id: String,
    required: bool,
    #[serde(default)]
    dependencies: Vec<String>,
    #[serde(flatten)]
    action: Action,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Check,
    Build,
    Unreachable,
    Run {
        #[serde(default)]
        entry: Option<String>,
        #[serde(default)]
        args: Vec<RuntimeValue>,
        expected: Expectation,
        #[serde(default)]
        max_steps: Option<u64>,
        #[serde(default)]
        max_frames: Option<usize>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Expectation {
    Unit,
    I32 { value: i32 },
    Bool { value: bool },
    Fault { code: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum CheckStatus {
    Passed,
    Failed,
    NotRun,
    Blocked,
    Error,
}

#[derive(Serialize)]
struct CheckRecord<'a> {
    id: &'a str,
    required: bool,
    dependencies: &'a [String],
    status: CheckStatus,
    coverage: &'static str,
    reason: Option<&'static str>,
    evidence_refs: Vec<String>,
}

impl<'a> CheckRecord<'a> {
    fn new(check: &'a Check) -> Self {
        Self {
            id: &check.id,
            required: check.required,
            dependencies: &check.dependencies,
            status: CheckStatus::NotRun,
            coverage: "none",
            reason: None,
            evidence_refs: Vec::new(),
        }
    }
}

pub fn read_plan(path: &Path) -> DiagnosticResult<VerificationPlan> {
    let bytes = fs::read(path)
        .map_err(|error| plan_error(format!("cannot read verification plan: {error}")))?;
    serde_json::from_slice(&bytes)
        .map_err(|error| plan_error(format!("invalid verification plan: {error}")))
}

pub(crate) fn verify(session: &Session, input: &ProjectInput, plan: &VerificationPlan) -> Response {
    let operation = "verify";
    let snapshot = match input.capture() {
        Ok(snapshot) => snapshot,
        Err(diagnostic) => {
            return session.response(
                operation,
                Status::Error,
                None,
                vec![*diagnostic],
                Value::Null,
            );
        }
    };
    let mut records = plan.checks.iter().map(CheckRecord::new).collect::<Vec<_>>();
    let mut evidence = BTreeMap::new();
    let mut diagnostics = Vec::new();
    let (status, overall) = match execution_order(plan, &snapshot) {
        Err(diagnostic) => {
            for record in &mut records {
                record.reason = Some("request_rejected");
            }
            diagnostics.push(*diagnostic);
            (Status::Error, "error")
        }
        Ok((order, dependencies)) => {
            let mut cache = session.cache_access(input);
            let mut frontend = None;
            let mut compiled = None;
            for index in order {
                let check = &plan.checks[index];
                if dependencies[index]
                    .iter()
                    .any(|&dependency| records[dependency].status != CheckStatus::Passed)
                {
                    records[index].status = CheckStatus::Blocked;
                    records[index].reason = Some("dependency_did_not_pass");
                    continue;
                }
                let observation = match &check.action {
                    Action::Check => match frontend.get_or_insert_with(|| {
                        analyze_snapshot(input, &snapshot, false, None, &mut cache)
                    }) {
                        Ok(_) => Observation::passed("project_frontend", Value::Null),
                        Err(diagnostic) => Observation::diagnostic(
                            "project_frontend",
                            "frontend_failed",
                            diagnostic,
                        ),
                    },
                    action => match compiled.get_or_insert_with(|| {
                        let program = analyze_snapshot(input, &snapshot, true, None, &mut cache)?
                            .expect("executable analysis produces IR");
                        verify_program(&input.manifest.language_profile, program)
                    }) {
                        Ok(program) => observe_ir(program, action),
                        Err(diagnostic) => {
                            Observation::diagnostic("project_build", "build_failed", diagnostic)
                        }
                    },
                };
                let reference = format!("ev:{}", check.id);
                if let Some(diagnostic) = &observation.diagnostic {
                    diagnostics.push((**diagnostic).clone());
                }
                evidence.insert(
                    reference.clone(),
                    json!({
                        "snapshot_id": snapshot.id,
                        "check_id": check.id,
                        "observation": observation.details,
                        "diagnostic": observation.diagnostic,
                    }),
                );
                records[index].status = observation.status;
                records[index].coverage = observation.coverage;
                records[index].reason = observation.reason;
                records[index].evidence_refs.push(reference);
            }
            aggregate(&records)
        }
    };
    let uncovered = records
        .iter()
        .filter(|check| check.status != CheckStatus::Passed)
        .map(|check| check.id)
        .collect::<Vec<_>>();
    let plan_bytes = serde_json::to_vec(plan).expect("verification plan is serializable");
    let mut manifest = input.manifest.clone();
    manifest.files.sort_unstable();
    let manifest_bytes = serde_json::to_vec(&manifest).expect("manifest is serializable");
    let result = json!({
        "schema_version": "verification.v1",
        "snapshot_id": snapshot.id,
        "language_profile": manifest.language_profile,
        "target": manifest.target,
        "manifest_digest": digest_bytes(&manifest_bytes),
        "compiler_version": env!("CARGO_PKG_VERSION"),
        "build_id": BUILD_ID,
        "interpreter_version": manifest.target,
        "invocation": {
            "operation": operation,
            "arguments_digest": digest_bytes(&plan_bytes),
            "plan_digest": digest_bytes(&plan_bytes),
        },
        "checks": records,
        "evidence": evidence,
        "outputs": [],
        "uncovered": uncovered,
        "overall_status": overall,
    });
    let mut response = session.response(operation, status, Some(snapshot.id), diagnostics, result);
    response.coverage = json!({"level":"verification_plan", "complete": uncovered.is_empty()});
    response
}

type ExecutionOrder = (Vec<usize>, Vec<Vec<usize>>);

fn execution_order(
    plan: &VerificationPlan,
    snapshot: &Snapshot,
) -> DiagnosticResult<ExecutionOrder> {
    if plan
        .expect_snapshot
        .as_ref()
        .is_some_and(|expected| expected != &snapshot.id)
    {
        return Err(Diagnostic::project_config(
            "E-VERIFY-SNAPSHOT",
            "verification input does not match the expected snapshot",
            "refresh the expected snapshot using the current project input",
        ));
    }
    let mut ids = BTreeMap::new();
    for (index, check) in plan.checks.iter().enumerate() {
        if check.id.trim().is_empty() || ids.insert(check.id.as_str(), index).is_some() {
            return Err(plan_error(
                "verification check IDs must be unique and nonempty",
            ));
        }
    }
    let mut dependents = vec![Vec::new(); ids.len()];
    let mut dependencies = vec![Vec::new(); ids.len()];
    let mut remaining = vec![0; ids.len()];
    for (index, check) in plan.checks.iter().enumerate() {
        for dependency in &check.dependencies {
            let prior = *ids.get(dependency.as_str()).ok_or_else(|| {
                plan_error(format!(
                    "check {} references unknown dependency {dependency}",
                    check.id
                ))
            })?;
            dependents[prior].push(index);
            dependencies[index].push(prior);
            remaining[index] += 1;
        }
    }
    let mut ready = remaining
        .iter()
        .enumerate()
        .filter_map(|(index, &count)| (count == 0).then_some(index))
        .collect::<VecDeque<_>>();
    let mut order = Vec::with_capacity(ids.len());
    while let Some(index) = ready.pop_front() {
        order.push(index);
        for &dependent in &dependents[index] {
            remaining[dependent] -= 1;
            if remaining[dependent] == 0 {
                ready.push_back(dependent);
            }
        }
    }
    if order.len() != ids.len() {
        return Err(plan_error("verification dependencies contain a cycle"));
    }
    Ok((order, dependencies))
}

fn plan_error(message: impl Into<String>) -> Box<Diagnostic> {
    Diagnostic::project_config(
        "E-VERIFY-PLAN",
        message,
        "provide a valid verification plan",
    )
}

fn aggregate(records: &[CheckRecord<'_>]) -> (Status, &'static str) {
    if records.is_empty() {
        return (Status::Ok, "not_requested");
    }
    let mut required = records.iter().filter(|record| record.required);
    if required
        .clone()
        .any(|record| record.status == CheckStatus::Failed)
    {
        (Status::Failed, "complete_fail")
    } else if required
        .clone()
        .any(|record| record.status == CheckStatus::Error)
    {
        (Status::Error, "error")
    } else if required.clone().next().is_some()
        && required.all(|record| record.status == CheckStatus::Passed)
    {
        (Status::Ok, "complete_pass")
    } else {
        (Status::Partial, "partial")
    }
}

struct Observation {
    status: CheckStatus,
    coverage: &'static str,
    reason: Option<&'static str>,
    details: Value,
    diagnostic: Option<Box<Diagnostic>>,
}

impl Observation {
    fn passed(coverage: &'static str, details: Value) -> Self {
        Self {
            status: CheckStatus::Passed,
            coverage,
            reason: None,
            details,
            diagnostic: None,
        }
    }

    fn diagnostic(coverage: &'static str, reason: &'static str, diagnostic: &Diagnostic) -> Self {
        let status = if diagnostic.category == "user_source"
            || (diagnostic.stage == "project_input"
                && matches!(diagnostic.code.as_str(), "E-C0-ENTRY" | "E-GO0-ENTRY"))
        {
            CheckStatus::Failed
        } else {
            CheckStatus::Error
        };
        Self {
            status,
            coverage,
            reason: Some(reason),
            details: Value::Null,
            diagnostic: Some(Box::new(diagnostic.clone())),
        }
    }
}

fn observe_ir(program: &VerifiedIr, action: &Action) -> Observation {
    match action {
        Action::Build => {
            let ir = program.program();
            let bytes = serde_json::to_vec(ir).expect("verified IR is serializable");
            Observation::passed("verified_ir", json!({"ir_digest": digest_bytes(&bytes)}))
        }
        Action::Unreachable => {
            let findings = program
                .program()
                .functions
                .iter()
                .map(|function| {
                    let mut seen = vec![false; function.blocks.len()];
                    let mut pending = vec![function.entry];
                    while let Some(block) = pending.pop() {
                        if std::mem::replace(&mut seen[block], true) {
                            continue;
                        }
                        match function.blocks[block].terminator {
                            Terminator::Return => {}
                            Terminator::Jump { target } => pending.push(target),
                            Terminator::Branch { if_true, if_false } => {
                                pending.extend([if_true, if_false])
                            }
                        }
                    }
                    let unreachable = seen
                        .iter()
                        .enumerate()
                        .filter_map(|(block, &seen)| (!seen).then_some(block))
                        .collect::<Vec<_>>();
                    json!({"function": function.name, "unreachable_blocks":unreachable})
                })
                .collect::<Vec<_>>();
            Observation::passed("all_ir_functions", json!({"findings":findings}))
        }
        Action::Run {
            entry,
            args,
            expected,
            max_steps,
            max_frames,
        } => {
            let entry = entry.as_deref().unwrap_or("main");
            let mut limits = RunLimits::default();
            if let Some(steps) = max_steps {
                limits.max_steps = *steps;
            }
            let max_frames = max_frames.unwrap_or(DEFAULT_MAX_FRAMES);
            let result = execute_function(program, entry, args, limits, max_frames);
            let (actual, diagnostic) = match result {
                Ok(None) => (Some(Expectation::Unit), None),
                Ok(Some(RuntimeValue::I32(value))) => (Some(Expectation::I32 { value }), None),
                Ok(Some(RuntimeValue::Bool(value))) => (Some(Expectation::Bool { value }), None),
                Err(diagnostic) => {
                    let actual =
                        (diagnostic.category == "runtime_fault").then(|| Expectation::Fault {
                            code: diagnostic.code.clone(),
                        });
                    (actual, Some(diagnostic))
                }
            };
            let details = json!({
                "entry":entry, "args":args, "expected":expected, "actual":actual,
                "max_steps":limits.max_steps, "max_frames":max_frames, "diagnostic":diagnostic,
            });
            let mut observation = Observation::passed("specified_execution_case", details);
            if actual.is_none() {
                observation.status = CheckStatus::Error;
                observation.reason = Some("execution_could_not_be_evaluated");
            } else if actual.as_ref() != Some(expected) {
                observation.status = CheckStatus::Failed;
                observation.reason = Some("expectation_mismatch");
            }
            if observation.status != CheckStatus::Passed {
                observation.diagnostic = diagnostic;
            }
            observation
        }
        Action::Check => unreachable!("frontend checks run before IR dispatch"),
    }
}

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_core::numerics::{sign_extend, truncate_bits};
use utiny_core::project::ProjectInput;
use utiny_core::source::{Snapshot, digest_bytes};
use utiny_ir::v2::{
    IntWidth, RunLimitsV2, TerminatorV2, VerifiedIrV2, VmValue, execute_v2_function, verify_ir_v2,
};
use utiny_ir::vm::{DEFAULT_MAX_FRAMES, RunLimits, RuntimeValue, execute_function};
use utiny_ir::{Terminator, VerifiedIr};

use crate::{
    AnalyzedProgram, BUILD_ID, CompiledProgram, Response, Session, Status, analyze_snapshot_any,
    verify_program,
};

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
        args: Vec<PlanValue>,
        expected: Expectation,
        #[serde(default)]
        max_steps: Option<u64>,
        #[serde(default)]
        max_frames: Option<usize>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum PlanValue {
    Bool { value: bool },
    I8 { value: i8 },
    U8 { value: u8 },
    I16 { value: i16 },
    U16 { value: u16 },
    I32 { value: i32 },
    U32 { value: u32 },
    I64 { value: i64 },
    U64 { value: u64 },
    F32 { bits: u32 },
    F64 { bits: u64 },
    Complex64 { re_bits: u32, im_bits: u32 },
    Complex128 { re_bits: u64, im_bits: u64 },
}

impl PlanValue {
    fn to_v1(&self) -> Option<RuntimeValue> {
        match *self {
            Self::I32 { value } => Some(RuntimeValue::I32(value)),
            Self::Bool { value } => Some(RuntimeValue::Bool(value)),
            _ => None,
        }
    }

    fn to_v2(&self) -> VmValue {
        match *self {
            Self::Bool { value } => VmValue::Bool { value },
            Self::I8 { value } => VmValue::Int {
                width: IntWidth::I8,
                signed: true,
                bits: u64::from(value as u8),
            },
            Self::U8 { value } => VmValue::Int {
                width: IntWidth::I8,
                signed: false,
                bits: u64::from(value),
            },
            Self::I16 { value } => VmValue::Int {
                width: IntWidth::I16,
                signed: true,
                bits: u64::from(value as u16),
            },
            Self::U16 { value } => VmValue::Int {
                width: IntWidth::I16,
                signed: false,
                bits: u64::from(value),
            },
            Self::I32 { value } => VmValue::Int {
                width: IntWidth::I32,
                signed: true,
                bits: u64::from(value as u32),
            },
            Self::U32 { value } => VmValue::Int {
                width: IntWidth::I32,
                signed: false,
                bits: u64::from(value),
            },
            Self::I64 { value } => VmValue::Int {
                width: IntWidth::I64,
                signed: true,
                bits: value as u64,
            },
            Self::U64 { value } => VmValue::Int {
                width: IntWidth::I64,
                signed: false,
                bits: value,
            },
            Self::F32 { bits } => VmValue::Float32 { bits },
            Self::F64 { bits } => VmValue::Float64 { bits },
            Self::Complex64 { re_bits, im_bits } => VmValue::Complex64 { re_bits, im_bits },
            Self::Complex128 { re_bits, im_bits } => VmValue::Complex128 { re_bits, im_bits },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Expectation {
    Unit,
    Bool { value: bool },
    I8 { value: i8 },
    U8 { value: u8 },
    I16 { value: i16 },
    U16 { value: u16 },
    I32 { value: i32 },
    U32 { value: u32 },
    I64 { value: i64 },
    U64 { value: u64 },
    F32 { bits: u32 },
    F64 { bits: u64 },
    Complex64 { re_bits: u32, im_bits: u32 },
    Complex128 { re_bits: u64, im_bits: u64 },
    Fault { code: String },
}

impl Expectation {
    fn from_v2_values(values: &[VmValue]) -> Option<Self> {
        match values {
            [] => Some(Self::Unit),
            [single] => Some(match *single {
                VmValue::Bool { value } => Self::Bool { value },
                VmValue::Int {
                    width: IntWidth::I8,
                    signed: true,
                    bits,
                } => Self::I8 {
                    value: sign_extend(bits, 8) as i8,
                },
                VmValue::Int {
                    width: IntWidth::I8,
                    signed: false,
                    bits,
                } => Self::U8 {
                    value: truncate_bits(bits, 8) as u8,
                },
                VmValue::Int {
                    width: IntWidth::I16,
                    signed: true,
                    bits,
                } => Self::I16 {
                    value: sign_extend(bits, 16) as i16,
                },
                VmValue::Int {
                    width: IntWidth::I16,
                    signed: false,
                    bits,
                } => Self::U16 {
                    value: truncate_bits(bits, 16) as u16,
                },
                VmValue::Int {
                    width: IntWidth::I32,
                    signed: true,
                    bits,
                } => Self::I32 {
                    value: sign_extend(bits, 32) as i32,
                },
                VmValue::Int {
                    width: IntWidth::I32,
                    signed: false,
                    bits,
                } => Self::U32 {
                    value: truncate_bits(bits, 32) as u32,
                },
                VmValue::Int {
                    width: IntWidth::I64,
                    signed: true,
                    bits,
                } => Self::I64 { value: bits as i64 },
                VmValue::Int {
                    width: IntWidth::I64,
                    signed: false,
                    bits,
                } => Self::U64 { value: bits },
                VmValue::Float32 { bits } => Self::F32 { bits },
                VmValue::Float64 { bits } => Self::F64 { bits },
                VmValue::Complex64 { re_bits, im_bits } => Self::Complex64 { re_bits, im_bits },
                VmValue::Complex128 { re_bits, im_bits } => Self::Complex128 { re_bits, im_bits },
                VmValue::Array { .. }
                | VmValue::Struct { .. }
                | VmValue::Union { .. }
                | VmValue::String { .. }
                | VmValue::Pointer { .. }
                | VmValue::FuncPtr { .. }
                | VmValue::Closure { .. }
                | VmValue::Map { .. }
                | VmValue::Interface { .. }
                | VmValue::Chan { .. }
                | VmValue::Slice { .. } => return None,
            }),
            _ => None,
        }
    }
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
            let mut frontend: Option<DiagnosticResult<()>> = None;
            let mut compiled: Option<DiagnosticResult<CompiledProgram>> = None;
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
                        analyze_snapshot_any(input, &snapshot, false, None, &mut cache).map(|_| ())
                    }) {
                        Ok(()) => Observation::passed("project_frontend", Value::Null),
                        Err(diagnostic) => Observation::diagnostic(
                            "project_frontend",
                            "frontend_failed",
                            diagnostic,
                        ),
                    },
                    action => match compiled.get_or_insert_with(|| {
                        match analyze_snapshot_any(input, &snapshot, true, None, &mut cache)? {
                            AnalyzedProgram::V1(program) => {
                                let program = program.expect("executable analysis produces IR");
                                verify_program(&input.manifest.language_profile, program)
                                    .map(CompiledProgram::V1)
                            }
                            AnalyzedProgram::V2(program) => {
                                let program = program.expect("executable v2 analysis produces IR");
                                verify_ir_v2(program, &input.manifest.language_profile)
                                    .map(CompiledProgram::V2)
                            }
                        }
                    }) {
                        Ok(CompiledProgram::V1(program)) => observe_ir_v1(program, action),
                        Ok(CompiledProgram::V2(program)) => observe_ir_v2(program, action),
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
                && matches!(
                    diagnostic.code.as_str(),
                    "E-C0-ENTRY" | "E-GO0-ENTRY" | "E-C11-ENTRY" | "E-GO1-ENTRY"
                )) {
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

fn observe_ir_v1(program: &VerifiedIr, action: &Action) -> Observation {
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
                    json!({"function": function.name, "unreachable_blocks": unreachable})
                })
                .collect::<Vec<_>>();
            Observation::passed("all_ir_functions", json!({"findings": findings}))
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
            let v1_args: Option<Vec<RuntimeValue>> = args.iter().map(PlanValue::to_v1).collect();
            let result = match v1_args {
                Some(ref converted) => {
                    execute_function(program, entry, converted, limits, max_frames)
                }
                None => Err(Diagnostic::project_config(
                    "E-VM-ARGUMENTS",
                    "argument type is not supported on utiny-vm32-v1",
                    "use i32 or bool arguments for 0.1 profiles",
                )),
            };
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
            finalize_run_observation(
                entry,
                args,
                expected,
                actual,
                diagnostic,
                limits.max_steps,
                max_frames,
            )
        }
        Action::Check => unreachable!("frontend checks run before IR dispatch"),
    }
}

fn observe_ir_v2(program: &VerifiedIrV2, action: &Action) -> Observation {
    match action {
        Action::Build => {
            let ir = program.program();
            let bytes = serde_json::to_vec(ir).expect("verified IR v2 is serializable");
            Observation::passed(
                "verified_ir",
                json!({
                    "ir_digest": digest_bytes(&bytes),
                    "type_table_digest": ir.type_table_digest,
                }),
            )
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
                            TerminatorV2::Return { .. } => {}
                            TerminatorV2::Jump { target } => pending.push(target),
                            TerminatorV2::Branch { if_true, if_false } => {
                                pending.extend([if_true, if_false])
                            }
                        }
                    }
                    let unreachable = seen
                        .iter()
                        .enumerate()
                        .filter_map(|(block, &seen)| (!seen).then_some(block))
                        .collect::<Vec<_>>();
                    json!({"function": function.name, "unreachable_blocks": unreachable})
                })
                .collect::<Vec<_>>();
            Observation::passed("all_ir_functions", json!({"findings": findings}))
        }
        Action::Run {
            entry,
            args,
            expected,
            max_steps,
            max_frames,
        } => {
            let entry = entry.as_deref().unwrap_or("main");
            let mut limits = RunLimitsV2::default();
            if let Some(steps) = max_steps {
                limits.max_steps = *steps;
            }
            if let Some(frames) = max_frames {
                limits.max_frames = *frames;
            }
            let v2_args: Vec<VmValue> = args.iter().map(PlanValue::to_v2).collect();
            let result = execute_v2_function(program, entry, &v2_args, limits);
            let (actual, diagnostic) = match result {
                Ok(values) => (Expectation::from_v2_values(&values), None),
                Err(diagnostic) => {
                    let actual =
                        (diagnostic.category == "runtime_fault").then(|| Expectation::Fault {
                            code: diagnostic.code.clone(),
                        });
                    (actual, Some(diagnostic))
                }
            };
            finalize_run_observation(
                entry,
                args,
                expected,
                actual,
                diagnostic,
                limits.max_steps,
                limits.max_frames,
            )
        }
        Action::Check => unreachable!("frontend checks run before IR dispatch"),
    }
}

fn finalize_run_observation(
    entry: &str,
    args: &[PlanValue],
    expected: &Expectation,
    actual: Option<Expectation>,
    diagnostic: Option<Box<Diagnostic>>,
    max_steps: u64,
    max_frames: usize,
) -> Observation {
    let details = json!({
        "entry": entry,
        "args": args,
        "expected": expected,
        "actual": actual,
        "max_steps": max_steps,
        "max_frames": max_frames,
        "diagnostic": diagnostic,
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

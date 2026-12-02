use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use serde_json::{Value, json};

use utiny_core::diagnostic::Diagnostic;
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{
    C0_PROFILE, C11_PROFILE, GO0_PROFILE, GO1_PROFILE, ProjectInput, TARGET, TARGET_VM64_V2,
    is_v2_profile, validate_profile, validate_profile_target_pair, validate_target,
};
use utiny_core::source::Snapshot;
use utiny_frontends::facts::AnalysisFacts;
use utiny_frontends::{c0, c11, go0, go1};
use utiny_ir::v2::artifact::ARTIFACT_FORMAT_V2;
use utiny_ir::v2::{ProgramIrV2, RunLimitsV2, VerifiedIrV2, VmValue, execute_v2, verify_ir_v2};
use utiny_ir::vm::{RunLimits, RunOutcome, execute};
use utiny_ir::{ProgramIr, VerifiedIr, verify_ir, verify_ir_go0};

pub mod artifact_io;
mod cache;
pub mod diagnostics;
pub mod evidence;
pub mod semantics;

pub use cache::CacheMode;
use cache::{Cache, CacheAccess};

static REQUEST_COUNTER: AtomicU64 = AtomicU64::new(1);
pub(crate) const ARTIFACT_FORMAT: &str = "utiny.ir.v1";
pub(crate) const BUILD_ID: &str = match option_env!("UTINY_BUILD_ID") {
    Some(build_id) => build_id,
    None => "dev",
};

struct CompileFailure {
    snapshot_id: Option<String>,
    diagnostic: Box<Diagnostic>,
}

pub(crate) enum AnalyzedProgram {
    V1(Option<ProgramIr>),
    V2(Option<ProgramIrV2>),
}

pub(crate) enum CompiledProgram {
    V1(VerifiedIr),
    V2(VerifiedIrV2),
}

impl CompiledProgram {
    pub(crate) fn snapshot_id(&self) -> &str {
        match self {
            Self::V1(ir) => &ir.program().snapshot_id,
            Self::V2(ir) => &ir.program().snapshot_id,
        }
    }

    pub(crate) fn target(&self) -> &str {
        match self {
            Self::V1(ir) => &ir.program().target,
            Self::V2(ir) => &ir.program().target,
        }
    }

    pub(crate) fn artifact_format(&self) -> &'static str {
        match self {
            Self::V1(_) => ARTIFACT_FORMAT,
            Self::V2(_) => ARTIFACT_FORMAT_V2,
        }
    }
}

fn compile_any(
    input: &ProjectInput,
    cache: &mut CacheAccess<'_>,
) -> Result<CompiledProgram, CompileFailure> {
    let (snapshot_id, analyzed) = analyze_any(input, true, cache)?;
    match analyzed {
        AnalyzedProgram::V1(program) => {
            let program = program.expect("executable frontend mode produces IR on success");
            verify_program(&input.manifest.language_profile, program)
                .map(CompiledProgram::V1)
                .map_err(|diagnostic| CompileFailure {
                    snapshot_id: Some(snapshot_id),
                    diagnostic,
                })
        }
        AnalyzedProgram::V2(program) => {
            let program = program.expect("executable v2 frontend mode produces IR on success");
            verify_ir_v2(program, &input.manifest.language_profile)
                .map(CompiledProgram::V2)
                .map_err(|diagnostic| CompileFailure {
                    snapshot_id: Some(snapshot_id),
                    diagnostic,
                })
        }
    }
}

fn verify_program(profile: &str, program: ProgramIr) -> Result<VerifiedIr, Box<Diagnostic>> {
    let verify = if profile == C0_PROFILE {
        verify_ir
    } else {
        verify_ir_go0
    };
    verify(program)
}

fn analyze_any(
    input: &ProjectInput,
    require_entry: bool,
    cache: &mut CacheAccess<'_>,
) -> Result<(String, AnalyzedProgram), CompileFailure> {
    let snapshot = input.capture().map_err(|diagnostic| CompileFailure {
        snapshot_id: None,
        diagnostic,
    })?;
    let program = analyze_snapshot_any(input, &snapshot, require_entry, None, cache).map_err(
        |diagnostic| CompileFailure {
            snapshot_id: Some(snapshot.id.clone()),
            diagnostic,
        },
    )?;
    Ok((snapshot.id, program))
}

pub(crate) fn analyze_snapshot_any(
    input: &ProjectInput,
    snapshot: &Snapshot,
    require_entry: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: &mut CacheAccess<'_>,
) -> Result<AnalyzedProgram, Box<Diagnostic>> {
    let manifest = &input.manifest;
    if is_v2_profile(&manifest.language_profile) {
        let frontend = match manifest.language_profile.as_str() {
            C11_PROFILE => c11::compile_with_cache,
            _ => go1::compile_with_cache,
        };
        cache
            .with_bodies_v2(snapshot, |lex, bodies| {
                frontend(
                    &snapshot.files,
                    &manifest.target,
                    &snapshot.id,
                    require_entry,
                    facts,
                    Some(lex),
                    Some(bodies),
                )
            })
            .map(AnalyzedProgram::V2)
            .map_err(|mut diagnostic| {
                diagnostics::bind_to_snapshot(&mut diagnostic, snapshot);
                diagnostic
            })
    } else {
        let frontend = match manifest.language_profile.as_str() {
            C0_PROFILE => c0::compile_with_cache,
            _ => go0::compile_with_cache,
        };
        cache
            .with_bodies(snapshot, |lex, bodies| {
                frontend(
                    &snapshot.files,
                    &manifest.target,
                    &snapshot.id,
                    require_entry,
                    facts,
                    Some(lex),
                    Some(bodies),
                )
            })
            .map(AnalyzedProgram::V1)
            .map_err(|mut diagnostic| {
                diagnostics::bind_to_snapshot(&mut diagnostic, snapshot);
                diagnostic
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    Failed,
    Partial,
    Error,
}

#[derive(Debug, Clone)]
pub struct CapabilitiesQuery {
    pub language_profile: Option<String>,
    pub target: Option<String>,
    pub operation: Option<String>,
}

pub use diagnostics::DiagnosticExplainQuery;
pub use semantics::{ImpactRequest, QueryRequest, SourceSelector, SymbolSelector};

#[derive(Debug, Clone)]
pub enum Request {
    Capabilities(CapabilitiesQuery),
    ProjectInspect(ProjectInput),
    Build(ProjectInput),
    Check(ProjectInput),
    CheckWithMode(ProjectInput, CacheMode),
    Verify(ProjectInput, evidence::VerificationPlan),
    DiagnosticExplain(DiagnosticExplainQuery),
    Query(QueryRequest),
    Impact(ImpactRequest),
}

#[derive(Debug, Clone, Serialize)]
pub struct CompilerIdentity {
    pub version: String,
    pub build_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Response {
    pub schema_version: String,
    pub operation: String,
    pub request_id: String,
    pub status: Status,
    pub compiler_identity: CompilerIdentity,
    pub snapshot_id: Option<String>,
    pub coverage: Value,
    pub diagnostics: Vec<Diagnostic>,
    pub result: Value,
}

#[derive(Debug, Default)]
pub struct Session {
    cache: Cache,
    cache_mode: CacheMode,
}

impl Session {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_cache_dir(directory: PathBuf) -> Self {
        let mut session = Self::new();
        session.cache.directory = Some(directory);
        session
    }

    pub fn with_cache_mode(mut self, mode: CacheMode) -> Self {
        self.cache_mode = mode;
        self
    }

    pub(crate) fn cache_access<'a>(&'a self, input: &'a ProjectInput) -> CacheAccess<'a> {
        CacheAccess::new(&self.cache, input, self.cache_mode)
    }

    pub fn execute(&self, request: Request) -> Response {
        match request {
            Request::Capabilities(query) => self.capabilities(query),
            Request::ProjectInspect(input) => self.project_inspect(input),
            Request::Build(input) => self.build(&input),
            Request::Check(input) => self.check(&input, self.cache_mode),
            Request::CheckWithMode(input, mode) => self.check(&input, mode),
            Request::Verify(input, plan) => evidence::verify(self, &input, &plan),
            Request::DiagnosticExplain(query) => diagnostics::explain(self, query),
            Request::Query(query) => semantics::query(self, query),
            Request::Impact(request) => semantics::impact(self, request),
        }
    }

    fn check(&self, input: &ProjectInput, mode: CacheMode) -> Response {
        let mut cache = CacheAccess::new(&self.cache, input, mode);
        let analysis = analyze_any(input, false, &mut cache);
        let result = json!({"target": input.manifest.target, "reuse": cache.reuse});
        match analysis {
            Ok((snapshot_id, _)) => {
                self.response("check", Status::Ok, Some(snapshot_id), Vec::new(), result)
            }
            Err(failure) => self.response(
                "check",
                Status::Failed,
                failure.snapshot_id,
                vec![*failure.diagnostic],
                result,
            ),
        }
    }

    fn build(&self, input: &ProjectInput) -> Response {
        let mut cache = self.cache_access(input);
        match compile_any(input, &mut cache) {
            Ok(CompiledProgram::V1(verified)) => {
                let snapshot_id = Some(verified.program().snapshot_id.clone());
                match execute(&verified, RunLimits::default()) {
                    Ok(outcome) => {
                        let language_result = match outcome {
                            RunOutcome::I32(value) => Some(value),
                            RunOutcome::Unit => None,
                        };
                        self.response(
                            "build",
                            Status::Ok,
                            snapshot_id,
                            Vec::new(),
                            json!({
                                "language_profile": input.manifest.language_profile,
                                "target": input.manifest.target,
                                "artifact_format": ARTIFACT_FORMAT,
                                "language_result": language_result,
                                "reuse": cache.reuse,
                            }),
                        )
                    }
                    Err(diagnostic) => self.response(
                        "build",
                        Status::Failed,
                        snapshot_id,
                        vec![*diagnostic],
                        json!({"artifact_format": Value::Null, "language_result": Value::Null, "reuse": cache.reuse}),
                    ),
                }
            }
            Ok(CompiledProgram::V2(verified)) => {
                let snapshot_id = Some(verified.program().snapshot_id.clone());
                let type_table_digest = verified.program().type_table_digest.clone();
                match execute_v2(&verified, RunLimitsV2::default()) {
                    Ok(values) => {
                        let language_result = v2_outcome_to_json(&values);
                        self.response(
                            "build",
                            Status::Ok,
                            snapshot_id,
                            Vec::new(),
                            json!({
                                "language_profile": input.manifest.language_profile,
                                "target": input.manifest.target,
                                "artifact_format": ARTIFACT_FORMAT_V2,
                                "type_table_digest": type_table_digest,
                                "numeric_semantics_version": NUMERIC_SEMANTICS_VERSION,
                                "language_result": language_result,
                                "reuse": cache.reuse,
                            }),
                        )
                    }
                    Err(diagnostic) => self.response(
                        "build",
                        Status::Failed,
                        snapshot_id,
                        vec![*diagnostic],
                        json!({"artifact_format": Value::Null, "language_result": Value::Null, "reuse": cache.reuse}),
                    ),
                }
            }
            Err(failure) => self.response(
                "build",
                Status::Failed,
                failure.snapshot_id,
                vec![*failure.diagnostic],
                json!({"artifact_format": Value::Null, "language_result": Value::Null, "reuse": cache.reuse}),
            ),
        }
    }

    fn capabilities(&self, query: CapabilitiesQuery) -> Response {
        let mut diagnostics: Vec<Diagnostic> = Vec::new();
        if let Some(profile) = query.language_profile.as_deref() {
            if let Err(diagnostic) = validate_profile(profile) {
                diagnostics.push(*diagnostic);
            }
        }
        if let Some(target) = query.target.as_deref() {
            if let Err(diagnostic) = validate_target(target) {
                diagnostics.push(*diagnostic);
            }
        }
        let (profile, target) = match (query.language_profile, query.target) {
            (Some(p), Some(t)) => {
                if diagnostics.is_empty() {
                    if let Err(diag) = validate_profile_target_pair(&p, &t) {
                        diagnostics.push(*diag);
                    }
                }
                (p, t)
            }
            (Some(p), None) => {
                let t = if is_v2_profile(&p) {
                    TARGET_VM64_V2.to_owned()
                } else {
                    TARGET.to_owned()
                };
                (p, t)
            }
            (None, Some(t)) => {
                let p = if t == TARGET_VM64_V2 {
                    C11_PROFILE.to_owned()
                } else {
                    C0_PROFILE.to_owned()
                };
                (p, t)
            }
            (None, None) => (C0_PROFILE.to_owned(), TARGET.to_owned()),
        };
        if let Some(operation) = query.operation.as_deref() {
            if !matches!(
                operation,
                "capabilities"
                    | "project.inspect"
                    | "query"
                    | "impact"
                    | "diagnostic.explain"
                    | "verify"
            ) {
                diagnostics.push(*Diagnostic::project_config(
                    "E-CAPABILITY-UNKNOWN-OPERATION",
                    format!("unsupported operation filter: {operation}"),
                    "use capabilities or project.inspect",
                ));
            }
        }
        let status = if diagnostics.is_empty() {
            Status::Ok
        } else {
            Status::Failed
        };
        let supported = diagnostics.is_empty();
        let data_model = if target == TARGET_VM64_V2 {
            json!({
                "version": DATA_MODEL_VERSION,
                "type_rules_version": TYPE_RULES_VERSION,
                "numeric_semantics_version": NUMERIC_SEMANTICS_VERSION,
                "endianness": "little",
                "pointer_width": 64,
                "c11_int_width": 32,
                "c11_long_width": 64,
                "c11_long_double_width": 64,
                "c11_char_signed": true,
                "c11_signed_overflow": "trap",
                "go1_int_width": 64,
                "go1_float_to_int_overflow": "saturate_zero_nan",
                "go1_map_iteration_order": "canonical_sorted",
                "canonical_f32_qnan": "0x7fc00000",
                "canonical_f64_qnan": "0x7ff8000000000000"
            })
        } else {
            json!({
                "version": "vm32-v1",
                "endianness": "little",
                "int_width": 32
            })
        };
        let type_capabilities = type_capability_matrix(&profile, &target);

        self.response(
            "capabilities",
            status,
            None,
            diagnostics,
            json!({
                "supported": supported,
                "language_profile": profile,
                "target": target,
                "version": env!("CARGO_PKG_VERSION"),
                "data_model": data_model,
                "type_capabilities": type_capabilities,
                "features": [
                    "capabilities",
                    "project.inspect",
                    "snapshot.capture",
                    "diagnostic.explain",
                    "query",
                    "impact",
                    "verify"
                ],
                "limits": {
                    "targets": [TARGET, TARGET_VM64_V2],
                    "language_profiles": [C0_PROFILE, GO0_PROFILE, C11_PROFILE, GO1_PROFILE],
                    "max_local_slots": 1024,
                    "max_type_depth": 64,
                    "max_by_value_aggregate_bytes": 65536
                },
                "explanations": [
                    "project.inspect accepts only explicitly listed files",
                    "inspect captures input but does not generate IR"
                ]
            }),
        )
    }

    fn project_inspect(&self, input: ProjectInput) -> Response {
        let profile = input.manifest.language_profile.clone();
        let target = input.manifest.target.clone();
        let files = input.manifest.files.clone();
        match input.capture() {
            Ok(snapshot) => {
                let status = if snapshot.diagnostics.is_empty() {
                    Status::Ok
                } else {
                    Status::Failed
                };
                self.response(
                    "project.inspect",
                    status,
                    Some(snapshot.id),
                    snapshot.diagnostics,
                    json!({
                        "language_profile": profile,
                        "target": target,
                        "files": snapshot.files.iter().map(|file| file.logical_path.clone()).collect::<Vec<_>>(),
                        "constraints": [
                            {"id": "project.explicit_files", "source": "manifest", "status": "valid"},
                            {"id": "project.target", "source": "manifest", "status": "valid"},
                            {"id": "project.language_profile", "source": "manifest", "status": "valid"}
                        ],
                        "entry_policy": "validated during build",
                        "ir": Value::Null
                    }),
                )
            }
            Err(diagnostic) => self.response(
                "project.inspect",
                Status::Failed,
                None,
                vec![*diagnostic],
                json!({
                    "language_profile": profile,
                    "target": target,
                    "files": files,
                    "constraints": [],
                    "ir": Value::Null
                }),
            ),
        }
    }

    pub(crate) fn response(
        &self,
        operation: &str,
        status: Status,
        snapshot_id: Option<String>,
        diagnostics: Vec<Diagnostic>,
        result: Value,
    ) -> Response {
        Response {
            schema_version: "utiny.response.v1".to_owned(),
            operation: operation.to_owned(),
            request_id: format!(
                "request-{}",
                REQUEST_COUNTER.fetch_add(1, Ordering::Relaxed)
            ),
            status,
            compiler_identity: CompilerIdentity {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                build_id: BUILD_ID.to_owned(),
            },
            snapshot_id,
            coverage: json!({"level": "project_input", "complete": true}),
            diagnostics,
            result,
        }
    }
}

pub(crate) fn v2_outcome_to_json(values: &[VmValue]) -> Value {
    match values {
        [] => Value::Null,
        [single] => single.to_json_value(),
        many => Value::Array(many.iter().map(VmValue::to_json_value).collect()),
    }
}

fn type_capability_matrix(profile: &str, target: &str) -> Vec<Value> {
    let is_v2 = is_v2_profile(profile) && target == TARGET_VM64_V2;
    let is_c11 = profile == C11_PROFILE && target == TARGET_VM64_V2;
    let is_go1 = profile == GO1_PROFILE && target == TARGET_VM64_V2;
    let cap = |id: &str, status: &str, milestone: &str, acceptance: &str| {
        json!({
            "id": id,
            "language_profile": profile,
            "target": target,
            "status": status,
            "milestone": milestone,
            "acceptance_id": acceptance,
        })
    };
    let s_v2 = if is_v2 {
        "supported"
    } else {
        "outside_profile"
    };
    let s_c11 = if is_c11 {
        "supported"
    } else {
        "outside_profile"
    };
    let s_go1 = if is_go1 {
        "supported"
    } else {
        "outside_profile"
    };

    vec![
        cap(
            "type.scalar.baseline_01",
            "supported",
            "0.1",
            "TYPE-BASE-01",
        ),
        cap("type.scalar.f32", s_v2, "M1", "TEST-M1-F32"),
        cap("type.scalar.f64", s_v2, "M1", "TEST-M1-F64"),
        cap("type.scalar.int_widths", s_v2, "M1", "TEST-M1-INT"),
        cap("type.scalar.bool", s_v2, "M1", "TEST-M1-BOOL"),
        cap("type.scalar.complex", s_v2, "M1", "TEST-M1-COMPLEX"),
        cap("type.const.untyped", s_go1, "M1", "TEST-M1-CONST"),
        cap("type.conversion.c11_uac", s_c11, "M1", "TEST-M1-C11-CONV"),
        cap(
            "type.conversion.go_explicit",
            s_go1,
            "M1",
            "TEST-M1-GO-CONV",
        ),
        cap("type.array.fixed", s_v2, "M2", "TEST-M2-ARRAY"),
        cap("type.struct.value", s_v2, "M2", "TEST-M2-STRUCT"),
        cap("type.struct.bitfield", s_c11, "M2", "TEST-M2-BITFIELD"),
        cap("type.struct.flex_array", s_c11, "M2", "TEST-M2-FAM"),
        cap("type.struct.embedding", s_go1, "M2", "TEST-M2-EMBED"),
        cap("type.enum.c11", s_c11, "M2", "TEST-M2-ENUM"),
        cap("type.alias_and_named", s_v2, "M2", "TEST-M2-ALIAS"),
        cap("type.memory.handle_vm", s_v2, "M3", "TEST-M3-MEM"),
        cap("type.pointer.c11", s_c11, "M3", "TEST-M3-CPTR"),
        cap("type.func_pointer.c11", s_c11, "M3", "TEST-M3-FPTR"),
        cap("type.union.c11", s_c11, "M3", "TEST-M3-UNION"),
        cap("type.array.vla", s_c11, "M3", "TEST-M3-VLA"),
        cap("type.qualifiers.c11", s_c11, "M3", "TEST-M3-QUAL"),
        cap("type.pointer.go", s_go1, "M3", "TEST-M3-GOPTR"),
        cap("type.string.go", s_go1, "M3", "TEST-M3-STR"),
        cap("type.slice.go", s_go1, "M3", "TEST-M3-SLICE"),
        cap("type.map.go", s_go1, "M4", "TEST-M4-MAP"),
        cap("type.closure.go", s_go1, "M4", "TEST-M4-CLOSURE"),
        cap("type.interface.go", s_go1, "M4", "TEST-M4-IFACE"),
        cap("type.chan.go", s_go1, "M5", "TEST-M5-CHAN"),
        cap("type.generics.go", s_go1, "M5", "TEST-M5-GEN"),
        cap("type.compat.incremental_v2", s_v2, "M6", "TEST-M6-PARITY"),
    ]
}

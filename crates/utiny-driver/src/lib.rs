use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use serde_json::{Value, json};

use utiny_core::diagnostic::Diagnostic;
use utiny_core::project::{
    C0_PROFILE, GO0_PROFILE, ProjectInput, TARGET, validate_profile, validate_target,
};
use utiny_core::source::Snapshot;
use utiny_frontends::facts::AnalysisFacts;
use utiny_frontends::{c0, go0};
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

fn compile(
    input: &ProjectInput,
    cache: &mut CacheAccess<'_>,
) -> Result<VerifiedIr, CompileFailure> {
    let (snapshot_id, program) = analyze(input, true, cache)?;
    let program = program.expect("executable frontend mode produces IR on success");
    verify_program(&input.manifest.language_profile, program).map_err(|diagnostic| CompileFailure {
        snapshot_id: Some(snapshot_id),
        diagnostic,
    })
}

fn verify_program(profile: &str, program: ProgramIr) -> Result<VerifiedIr, Box<Diagnostic>> {
    let verify = if profile == C0_PROFILE {
        verify_ir
    } else {
        verify_ir_go0
    };
    verify(program)
}

fn analyze(
    input: &ProjectInput,
    require_entry: bool,
    cache: &mut CacheAccess<'_>,
) -> Result<(String, Option<ProgramIr>), CompileFailure> {
    let snapshot = input.capture().map_err(|diagnostic| CompileFailure {
        snapshot_id: None,
        diagnostic,
    })?;
    let program =
        analyze_snapshot(input, &snapshot, require_entry, None, cache).map_err(|diagnostic| {
            CompileFailure {
                snapshot_id: Some(snapshot.id.clone()),
                diagnostic,
            }
        })?;
    Ok((snapshot.id, program))
}

fn analyze_snapshot(
    input: &ProjectInput,
    snapshot: &Snapshot,
    require_entry: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: &mut CacheAccess<'_>,
) -> Result<Option<ProgramIr>, Box<Diagnostic>> {
    let manifest = &input.manifest;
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
        .map_err(|mut diagnostic| {
            diagnostics::bind_to_snapshot(&mut diagnostic, snapshot);
            diagnostic
        })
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
        let analysis = analyze(input, false, &mut cache);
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
        let result = compile(input, &mut cache).and_then(|verified| {
            let snapshot_id = Some(verified.program().snapshot_id.clone());
            match execute(&verified, RunLimits::default()) {
                Ok(outcome) => Ok((snapshot_id, outcome)),
                Err(diagnostic) => Err(CompileFailure {
                    snapshot_id,
                    diagnostic,
                }),
            }
        });
        match result {
            Ok((snapshot_id, outcome)) => {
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
        let profile = query
            .language_profile
            .unwrap_or_else(|| C0_PROFILE.to_owned());
        let target = query.target.unwrap_or_else(|| TARGET.to_owned());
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
                    "targets": [TARGET],
                    "language_profiles": [C0_PROFILE, GO0_PROFILE]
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

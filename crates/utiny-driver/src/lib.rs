use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use utiny_core::diagnostic::{
    DEFAULT_MAX_DIAGNOSTICS, Diagnostic, DiagnosticLimits, TruncationMeta,
};
use utiny_core::diagnostic_bag::{DiagnosticBag, FinalizedDiagnostics};
use utiny_core::diagnostic_explain::ExplainRule;
use utiny_core::project::{
    EntrySignaturePolicy, validate_profile, validate_profile_target_pair, validate_target,
};
use utiny_core::workspace::WorkspaceSnapshot;
use utiny_frontends::registry::{FrontendRegistry, ensure_builtin_registered};
use utiny_frontends::spi::{CompilationMode, FrontendProgram, ProjectCompileContext};
use utiny_ir::v2::artifact::ARTIFACT_FORMAT_V2;
use utiny_ir::v2::{
    ProgramIrV2, RunLimitsV2, VerifiedIrV2, VmExecResult, VmValue, execute_v2_function_with_output,
    execute_v2_with_output, link_modules_v2_bag, verify_ir_v2,
};
use utiny_ir::vm::{DEFAULT_MAX_FRAMES, RunLimits, RuntimeValue, execute, execute_function};
use utiny_ir::{ProgramIr, VerifiedIr, verify_ir, verify_ir_go0};

pub mod artifact_io;
pub mod cache;
pub mod diagnostics;
pub mod graph;
mod parallel;

use artifact_io::{CommandError, DiagnosticReport, RunOutput};
pub use cache::{
    BodyReuse, CacheMode, FileReuse, FunctionReuse, ModuleReuse, ModuleReuseEntry, Reuse,
};
use cache::{Cache, CacheAccess};
pub use graph::DependencyGraph;
pub use utiny_core::project::ProjectInput;
pub use utiny_frontends::registry::FrontendRegistry as RegisteredFrontends;
pub use utiny_frontends::spi::LanguageFrontend;

pub(crate) const ARTIFACT_FORMAT: &str = "utiny.ir.v1";
pub(crate) const BUILD_ID: &str = match option_env!("UTINY_BUILD_ID") {
    Some(build_id) => build_id,
    None => "dev",
};

pub(crate) struct CompileFailure {
    pub(crate) snapshot_id: Option<String>,
    pub(crate) diagnostics: Vec<Diagnostic>,
    pub(crate) sources: BTreeMap<String, String>,
    pub(crate) suppressed_cascade_count: usize,
    pub(crate) truncation: Option<TruncationMeta>,
}

impl CompileFailure {
    fn single(snapshot_id: Option<String>, diagnostic: Box<Diagnostic>) -> Self {
        Self {
            snapshot_id,
            diagnostics: vec![*diagnostic],
            sources: BTreeMap::new(),
            suppressed_cascade_count: 0,
            truncation: None,
        }
    }

    pub(crate) fn primary_diagnostic(&self) -> Box<Diagnostic> {
        Box::new(self.diagnostics.first().cloned().unwrap_or_else(|| {
            *Diagnostic::project_config(
                "E-INTERNAL",
                "compilation failed without diagnostic details",
                "rerun check to inspect diagnostics",
            )
        }))
    }
}

pub(crate) enum AnalyzedProgram {
    V1(Option<ProgramIr>),
    V2(Option<ProgramIrV2>),
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum CompiledProgram {
    V1(VerifiedIr),
    V2(VerifiedIrV2),
}

impl CompiledProgram {
    pub fn snapshot_id(&self) -> &str {
        match self {
            Self::V1(ir) => &ir.program().snapshot_id,
            Self::V2(ir) => &ir.program().snapshot_id,
        }
    }

    pub fn target(&self) -> &str {
        match self {
            Self::V1(ir) => &ir.program().target,
            Self::V2(ir) => &ir.program().target,
        }
    }

    pub fn artifact_format(&self) -> &'static str {
        match self {
            Self::V1(_) => ARTIFACT_FORMAT,
            Self::V2(_) => ARTIFACT_FORMAT_V2,
        }
    }

    pub fn execute_entry(&self, limits: RunLimitsV2) -> Result<RunOutput, Box<Diagnostic>> {
        match self {
            Self::V1(verified) => {
                let lim = RunLimits {
                    max_steps: limits.max_steps,
                };
                execute(verified, lim).map(RunOutput::V1)
            }
            Self::V2(verified) => execute_v2_with_output(verified, limits).map(RunOutput::V2),
        }
    }

    pub fn execute_v1_function(
        &self,
        name: &str,
        args: &[RuntimeValue],
        limits: RunLimits,
    ) -> Result<Option<RuntimeValue>, Box<Diagnostic>> {
        match self {
            Self::V1(verified) => {
                execute_function(verified, name, args, limits, DEFAULT_MAX_FRAMES)
            }
            Self::V2(_) => Err(Diagnostic::project_config(
                "E-ARTIFACT-FORMAT",
                "program is IR v2; use execute_v2_function",
                "call execute_v2_function for v2 programs",
            )),
        }
    }

    pub fn execute_v2_function(
        &self,
        name: &str,
        args: &[VmValue],
        limits: RunLimitsV2,
    ) -> Result<VmExecResult, Box<Diagnostic>> {
        match self {
            Self::V2(verified) => execute_v2_function_with_output(verified, name, args, limits),
            Self::V1(_) => Err(Diagnostic::project_config(
                "E-ARTIFACT-FORMAT",
                "program is IR v1; use execute_v1_function",
                "call execute_v1_function for v1 programs",
            )),
        }
    }
}

/// Pure-compiler `check` outcome (no Agent/Harness/Loop control envelope).
#[derive(Debug, Clone)]
pub struct CheckOutcome {
    pub ok: bool,
    pub snapshot_id: Option<String>,
    pub diagnostics: Vec<Diagnostic>,
    pub sources: BTreeMap<String, String>,
    pub error_count: usize,
    pub warning_count: usize,
    pub suppressed_cascade_count: usize,
    pub truncation: Option<TruncationMeta>,
    pub reuse: Reuse,
}

impl CheckOutcome {
    pub fn into_report(self) -> DiagnosticReport {
        let exit_code = if self.ok {
            0
        } else if self.snapshot_id.is_some() {
            1
        } else {
            2
        };
        let truncated_total = self
            .truncation
            .as_ref()
            .filter(|t| t.truncated)
            .map(|t| t.total_count);
        DiagnosticReport {
            exit_code,
            diagnostics: self.diagnostics,
            sources: self.sources,
            suppressed_cascade_count: self.suppressed_cascade_count,
            truncated_total,
        }
    }
}

/// Pure-compiler in-memory `build` outcome (verified executable IR + warnings + cache reuse stats).
#[derive(Debug, Clone)]
pub struct BuildOutcome {
    pub snapshot_id: String,
    pub artifact_format: &'static str,
    pub target: String,
    pub program: CompiledProgram,
    pub warnings: Vec<Diagnostic>,
    pub sources: BTreeMap<String, String>,
    pub reuse: Reuse,
}

pub(crate) struct AnalysisOutcome {
    pub(crate) program: AnalyzedProgram,
    pub(crate) finalized: FinalizedDiagnostics,
    pub(crate) sources: BTreeMap<String, String>,
}

pub(crate) fn workspace_utf8_map(ws: &WorkspaceSnapshot) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for h in &ws.headers {
        if let Ok(text) = std::str::from_utf8(&h.bytes) {
            map.insert(h.logical_path.clone(), text.to_owned());
        }
    }
    for f in &ws.snapshot.files {
        if let Ok(text) = std::str::from_utf8(&f.bytes) {
            map.insert(f.logical_path.clone(), text.to_owned());
        }
    }
    map
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn analyze_workspace_bag(
    registry: &FrontendRegistry,
    profile: &str,
    target: &str,
    ws: &WorkspaceSnapshot,
    require_entry: bool,
    cache: &mut CacheAccess<'_>,
    limits: DiagnosticLimits,
    deny_warnings: bool,
    native_extern: bool,
) -> AnalysisOutcome {
    let sources = workspace_utf8_map(ws);
    if let Err(err) = validate_profile(profile)
        .and_then(|()| validate_target(target))
        .and_then(|()| validate_profile_target_pair(profile, target))
    {
        let mut bag = DiagnosticBag::new(limits);
        bag.push_boxed(err);
        let finalized = bag.finalize_with_options(&sources, deny_warnings);
        return AnalysisOutcome {
            program: AnalyzedProgram::V2(None),
            finalized,
            sources,
        };
    }

    let Some(frontend) = registry.get(profile) else {
        let mut bag = DiagnosticBag::new(limits);
        let err = validate_profile(profile).err().unwrap_or_else(|| {
            Diagnostic::project_config(
                "E-PROJECT-UNKNOWN-PROFILE",
                format!("unsupported language profile: {profile}"),
                "use a registered language profile",
            )
        });
        bag.push_boxed(err);
        let finalized = bag.finalize_with_options(&sources, deny_warnings);
        return AnalysisOutcome {
            program: AnalyzedProgram::V2(None),
            finalized,
            sources,
        };
    };

    let (program, mut bag) = match frontend.compilation_mode() {
        CompilationMode::WholeProjectV1 => {
            let jobs = cache.jobs;
            let out = cache.with_bodies(&ws.snapshot, |lex, bodies| {
                let mut ctx = ProjectCompileContext {
                    workspace: ws,
                    target,
                    snapshot_id: &ws.snapshot.id,
                    require_entry,
                    collect_facts: false,
                    jobs,
                    limits,
                    lex_cache: Some(lex),
                    body_cache_v1: Some(bodies),
                    body_cache_v2: None,
                };
                let out = frontend.compile_project(&mut ctx);
                if out.diagnostics.has_errors() {
                    Err(Box::new(out))
                } else {
                    Ok(out)
                }
            });
            let out = match out {
                Ok(o) => o,
                Err(o) => *o,
            };
            let prog = match out.program {
                FrontendProgram::V1(p) => AnalyzedProgram::V1(Some(p)),
                _ => AnalyzedProgram::V1(None),
            };
            (prog, out.diagnostics)
        }
        CompilationMode::WholeProjectV2 => {
            let jobs = cache.jobs;
            let out = cache.with_bodies_v2(&ws.snapshot, |lex, bodies| {
                let mut ctx = ProjectCompileContext {
                    workspace: ws,
                    target,
                    snapshot_id: &ws.snapshot.id,
                    require_entry,
                    collect_facts: false,
                    jobs,
                    limits,
                    lex_cache: Some(lex),
                    body_cache_v1: None,
                    body_cache_v2: Some(bodies),
                };
                let out = frontend.compile_project(&mut ctx);
                if out.diagnostics.has_errors() {
                    Err(Box::new(out))
                } else {
                    Ok(out)
                }
            });
            let out = match out {
                Ok(o) => o,
                Err(o) => *o,
            };
            if !out.package_interfaces.is_empty() {
                parallel::record_package_interfaces(profile, &out.package_interfaces, cache);
            }
            let prog = match out.program {
                FrontendProgram::V2(p) => AnalyzedProgram::V2(Some(p)),
                _ => AnalyzedProgram::V2(None),
            };
            (prog, out.diagnostics)
        }
        CompilationMode::ModularV2 => {
            let jobs = cache.jobs;
            let outcome = parallel::compile_modular_v2_parallel(
                frontend.as_ref(),
                ws,
                &ws.snapshot,
                profile,
                target,
                cache,
                jobs,
                limits,
                false,
            );
            let mut bag = outcome.diagnostics;
            let mut linked_prog: Option<ProgramIrV2> = None;
            if !bag.has_errors() {
                let entry_sym = frontend.entry_symbol();
                let stdlib_libs = frontend.stdlib_archives(ws);
                let has_entry = outcome
                    .modules
                    .iter()
                    .any(|m| m.module().exports.iter().any(|e| e.symbol == entry_sym));
                if require_entry || has_entry {
                    let link_result = if native_extern {
                        utiny_ir::v2::link_modules_v2_bag_extern(
                            profile,
                            target,
                            &ws.snapshot.id,
                            entry_sym,
                            &outcome.modules,
                            &stdlib_libs,
                            limits,
                            true,
                        )
                    } else {
                        link_modules_v2_bag(
                            profile,
                            target,
                            &ws.snapshot.id,
                            entry_sym,
                            &outcome.modules,
                            &stdlib_libs,
                            limits,
                        )
                    };
                    match link_result {
                        Ok(verified) => {
                            if require_entry {
                                linked_prog = Some(verified.program().clone());
                            }
                        }
                        Err(link_bag) => {
                            bag.merge(link_bag);
                        }
                    }
                }
            }
            (AnalyzedProgram::V2(linked_prog), bag)
        }
    };

    if bag.is_empty() && !ws.snapshot.diagnostics.is_empty() {
        for d in &ws.snapshot.diagnostics {
            bag.push(d.clone());
        }
    }
    let mut finalized = bag.finalize_with_options(&sources, deny_warnings);
    diagnostics::enrich_diagnostics_for_profile(
        &mut finalized.diagnostics,
        &ws.snapshot,
        Some(profile),
        |d, s| frontend.build_suggestion(d, s),
    );
    AnalysisOutcome {
        program,
        finalized,
        sources,
    }
}

pub(crate) type CompiledUnitResult = (CompiledProgram, Vec<Diagnostic>, BTreeMap<String, String>);

pub(crate) fn compile_any_with_session(
    session: &Session,
    input: &ProjectInput,
    cache: &mut CacheAccess<'_>,
) -> Result<CompiledUnitResult, Box<CompileFailure>> {
    compile_any_with_session_extern(session, input, cache, session.native_extern)
}

pub(crate) fn compile_any_with_session_extern(
    session: &Session,
    input: &ProjectInput,
    cache: &mut CacheAccess<'_>,
    native_extern: bool,
) -> Result<CompiledUnitResult, Box<CompileFailure>> {
    let (snapshot_id, analyzed, warnings, sources) =
        analyze_any_with_session_extern(session, input, true, cache, native_extern)?;
    let profile = &input.manifest.language_profile;
    let verified = match analyzed {
        AnalyzedProgram::V1(program) => {
            let program = program.expect("executable frontend mode produces IR on success");
            let policy = session
                .registry()
                .get(profile)
                .map(|f| f.descriptor().entry_policy)
                .unwrap_or(EntrySignaturePolicy::UnitReturn);
            verify_v1_program(policy, program)
                .map(CompiledProgram::V1)
                .map_err(|diagnostic| {
                    Box::new(CompileFailure {
                        snapshot_id: Some(snapshot_id),
                        diagnostics: vec![*diagnostic],
                        sources: sources.clone(),
                        suppressed_cascade_count: 0,
                        truncation: None,
                    })
                })?
        }
        AnalyzedProgram::V2(program) => {
            let program = program.expect("executable v2 frontend mode produces IR on success");
            verify_ir_v2(program, profile)
                .map(CompiledProgram::V2)
                .map_err(|diagnostic| {
                    Box::new(CompileFailure {
                        snapshot_id: Some(snapshot_id),
                        diagnostics: vec![*diagnostic],
                        sources: sources.clone(),
                        suppressed_cascade_count: 0,
                        truncation: None,
                    })
                })?
        }
    };
    Ok((verified, warnings, sources))
}

#[allow(clippy::type_complexity)]
pub(crate) fn analyze_any_with_session(
    session: &Session,
    input: &ProjectInput,
    require_entry: bool,
    cache: &mut CacheAccess<'_>,
) -> Result<
    (
        String,
        AnalyzedProgram,
        Vec<Diagnostic>,
        BTreeMap<String, String>,
    ),
    Box<CompileFailure>,
> {
    analyze_any_with_session_extern(session, input, require_entry, cache, session.native_extern)
}

#[allow(clippy::type_complexity)]
pub(crate) fn analyze_any_with_session_extern(
    session: &Session,
    input: &ProjectInput,
    require_entry: bool,
    cache: &mut CacheAccess<'_>,
    native_extern: bool,
) -> Result<
    (
        String,
        AnalyzedProgram,
        Vec<Diagnostic>,
        BTreeMap<String, String>,
    ),
    Box<CompileFailure>,
> {
    let ws = input
        .capture_workspace()
        .map_err(|diagnostic| Box::new(CompileFailure::single(None, diagnostic)))?;
    let limits = DiagnosticLimits::clamped(
        session.max_diagnostics,
        DiagnosticLimits::default().max_recovery_steps,
    );
    let outcome = analyze_workspace_bag(
        session.registry(),
        &input.manifest.language_profile,
        &input.manifest.target,
        &ws,
        require_entry,
        cache,
        limits,
        session.deny_warnings,
        native_extern,
    );
    if outcome.finalized.has_errors() {
        return Err(Box::new(CompileFailure {
            snapshot_id: Some(ws.snapshot.id),
            diagnostics: outcome.finalized.diagnostics,
            sources: outcome.sources,
            suppressed_cascade_count: outcome.finalized.suppressed_cascade_count,
            truncation: outcome
                .finalized
                .truncation
                .truncated
                .then_some(outcome.finalized.truncation),
        }));
    }
    Ok((
        ws.snapshot.id,
        outcome.program,
        outcome.finalized.diagnostics,
        outcome.sources,
    ))
}

fn verify_v1_program(
    policy: EntrySignaturePolicy,
    program: ProgramIr,
) -> Result<VerifiedIr, Box<Diagnostic>> {
    match policy {
        EntrySignaturePolicy::I32Return => verify_ir(program),
        EntrySignaturePolicy::UnitReturn | EntrySignaturePolicy::AnyScalarOrUnit => {
            verify_ir_go0(program)
        }
    }
}

#[derive(Debug)]
pub struct Session {
    cache: Cache,
    cache_mode: CacheMode,
    jobs: usize,
    max_diagnostics: usize,
    deny_warnings: bool,
    custom_registry: Option<Arc<FrontendRegistry>>,
    /// Permit native-external imports at link time (whole-program `extern_imports`,
    /// AC-NATIVE-07). Set by `build_native_artifact` so `-L DIR -l LIB` native
    /// library symbols survive whole-program linking.
    native_extern: bool,
}

impl Default for Session {
    fn default() -> Self {
        ensure_builtin_registered();
        Self {
            cache: Cache::default(),
            cache_mode: CacheMode::Default,
            jobs: 1,
            max_diagnostics: DEFAULT_MAX_DIAGNOSTICS,
            deny_warnings: false,
            custom_registry: None,
            native_extern: false,
        }
    }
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

    pub fn with_jobs(mut self, jobs: usize) -> Self {
        self.jobs = parallel::effective_jobs(jobs);
        self
    }

    pub fn with_cache_max_bytes(mut self, max_bytes: u64) -> Self {
        self.cache.max_bytes = max_bytes.max(1024);
        self
    }

    pub fn with_max_diagnostics(mut self, max_diagnostics: usize) -> Self {
        self.max_diagnostics = max_diagnostics.clamp(1, utiny_core::MAX_DIAGNOSTICS_CAP);
        self
    }

    pub fn with_deny_warnings(mut self, deny_warnings: bool) -> Self {
        self.deny_warnings = deny_warnings;
        self
    }

    /// Permits native-external imports at link time (`-L DIR -l LIB` native library
    /// symbols survive whole-program linking as `extern_imports`, AC-NATIVE-07).
    pub fn with_native_extern(mut self, native_extern: bool) -> Self {
        self.native_extern = native_extern;
        self
    }

    pub fn with_registry(mut self, registry: Arc<FrontendRegistry>) -> Self {
        self.custom_registry = Some(registry);
        self
    }

    pub fn jobs(&self) -> usize {
        self.jobs
    }

    pub fn max_diagnostics(&self) -> usize {
        self.max_diagnostics
    }

    pub fn deny_warnings(&self) -> bool {
        self.deny_warnings
    }

    pub fn registry(&self) -> &FrontendRegistry {
        match &self.custom_registry {
            Some(reg) => reg.as_ref(),
            None => FrontendRegistry::builtin(),
        }
    }

    pub(crate) fn cache_access<'a>(&'a self, input: &'a ProjectInput) -> CacheAccess<'a> {
        CacheAccess::with_jobs(&self.cache, input, self.cache_mode, self.jobs)
    }

    /// Type-checks and statically validates a project without generating an executable artifact.
    pub fn check(&self, input: &ProjectInput) -> CheckOutcome {
        self.check_with_mode(input, self.cache_mode)
    }

    pub fn check_with_mode(&self, input: &ProjectInput, mode: CacheMode) -> CheckOutcome {
        let mut cache = CacheAccess::with_jobs(&self.cache, input, mode, self.jobs);
        let ws = match input.capture_workspace() {
            Ok(ws) => ws,
            Err(diag) => {
                return CheckOutcome {
                    ok: false,
                    snapshot_id: None,
                    diagnostics: vec![*diag],
                    sources: BTreeMap::new(),
                    error_count: 1,
                    warning_count: 0,
                    suppressed_cascade_count: 0,
                    truncation: None,
                    reuse: cache.reuse,
                };
            }
        };
        let limits = DiagnosticLimits::clamped(
            self.max_diagnostics,
            DiagnosticLimits::default().max_recovery_steps,
        );
        let outcome = analyze_workspace_bag(
            self.registry(),
            &input.manifest.language_profile,
            &input.manifest.target,
            &ws,
            false,
            &mut cache,
            limits,
            self.deny_warnings,
            self.native_extern,
        );
        let ok = !outcome.finalized.has_errors();
        let truncation = outcome
            .finalized
            .truncation
            .truncated
            .then_some(outcome.finalized.truncation);
        CheckOutcome {
            ok,
            snapshot_id: Some(ws.snapshot.id),
            diagnostics: outcome.finalized.diagnostics,
            sources: outcome.sources,
            error_count: outcome.finalized.error_count,
            warning_count: outcome.finalized.warning_count,
            suppressed_cascade_count: outcome.finalized.suppressed_cascade_count,
            truncation,
            reuse: cache.reuse,
        }
    }

    /// Compiles and verifies a project into an in-memory executable `CompiledProgram`.
    pub fn build(&self, input: &ProjectInput) -> Result<BuildOutcome, DiagnosticReport> {
        let mut cache = self.cache_access(input);
        let (program, warnings, sources) =
            compile_any_with_session(self, input, &mut cache).map_err(DiagnosticReport::from)?;
        Ok(BuildOutcome {
            snapshot_id: program.snapshot_id().to_owned(),
            artifact_format: program.artifact_format(),
            target: program.target().to_owned(),
            program,
            warnings,
            sources,
            reuse: cache.reuse,
        })
    }

    /// Builds the first-class dependency graph (`utiny.graph.v1`) for a project.
    pub fn graph(&self, input: &ProjectInput) -> Result<DependencyGraph, DiagnosticReport> {
        let ws = input
            .capture_workspace()
            .map_err(|d| DiagnosticReport::from(CommandError::Invalid(d)))?;
        let sources = workspace_utf8_map(&ws);
        let profile = input.manifest.language_profile.as_str();
        match graph::build_dependency_graph_with_registry(self.registry(), profile, &ws) {
            Ok(g) => {
                if !g.cycles.is_empty() {
                    let mut d = *Diagnostic::project_config(
                        "E-DEP-CYCLE",
                        format!("dependency graph contains cycles: {:?}", g.cycles),
                        "break the circular import between the listed modules",
                    );
                    d.stage = "import".to_owned();
                    d.anchor = Some(format!("cycle:{:?}", g.cycles));
                    if let Some(frontend) = self.registry().get(profile) {
                        diagnostics::enrich_diagnostics_for_profile(
                            std::slice::from_mut(&mut d),
                            &ws.snapshot,
                            Some(profile),
                            |diag, s| frontend.build_suggestion(diag, s),
                        );
                    }
                    return Err(DiagnosticReport {
                        exit_code: 1,
                        diagnostics: vec![d],
                        sources,
                        suppressed_cascade_count: 0,
                        truncated_total: None,
                    });
                }
                Ok(g)
            }
            Err(bag) => {
                let mut finalized = bag.finalize_with_options(&sources, self.deny_warnings);
                if let Some(frontend) = self.registry().get(profile) {
                    diagnostics::enrich_diagnostics_for_profile(
                        &mut finalized.diagnostics,
                        &ws.snapshot,
                        Some(profile),
                        |d, s| frontend.build_suggestion(d, s),
                    );
                }
                Err(DiagnosticReport {
                    exit_code: 1,
                    diagnostics: finalized.diagnostics,
                    sources,
                    suppressed_cascade_count: finalized.suppressed_cascade_count,
                    truncated_total: finalized
                        .truncation
                        .truncated
                        .then_some(finalized.truncation.total_count),
                })
            }
        }
    }

    /// Looks up a diagnostic explanation rule for `utiny --explain CODE`.
    pub fn explain(&self, id: &str, language_profile: Option<&str>) -> Option<ExplainRule> {
        let mut extra = self.registry().all_explain_rules();
        extra.extend(utiny_backend::registry::BackendRegistry::builtin().all_explain_rules());
        extra.extend(utiny_lir::explain_rules());
        diagnostics::lookup_explain_rule(id, language_profile, &extra)
    }

    /// Returns all known diagnostic explain IDs registered across core and all SPI frontends.
    pub fn all_explain_ids(&self) -> Vec<String> {
        let mut extra = self.registry().all_explain_rules();
        extra.extend(utiny_backend::registry::BackendRegistry::builtin().all_explain_rules());
        extra.extend(utiny_lir::explain_rules());
        diagnostics::build_explain_registry(&extra).all_ids()
    }
}

/// Lowers a verified IR v2 program to SSA LIR and verifies every lowered
/// function (0.8 Phase 2 P2-2). Unsupported constructs surface as ordinary
/// pure-compiler diagnostics, so `utiny --explain E-LIR-*` keeps working.
pub fn lower_to_lir(
    program: &utiny_ir::v2::VerifiedIrV2,
) -> Result<Vec<utiny_lir::LirFunction>, DiagnosticReport> {
    let report = |d: Box<Diagnostic>| DiagnosticReport {
        exit_code: 1,
        diagnostics: vec![*d],
        sources: std::collections::BTreeMap::new(),
        suppressed_cascade_count: 0,
        truncated_total: None,
    };
    let funcs = utiny_lir::lower::lower_program_to_lir(program).map_err(report)?;
    for f in &funcs {
        utiny_lir::verify_lir_ssa(f).map_err(report)?;
    }
    Ok(funcs)
}

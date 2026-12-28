use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use crate::workspace::ProjectInput;
use utiny_base::diagnostic::{DEFAULT_MAX_DIAGNOSTICS, DiagnosticLimits};
use utiny_base::diagnostic_explain::ExplainRule;
use utiny_frontends::registry::{FrontendRegistry, ensure_builtin_registered};

use crate::analyze::analyze_workspace_bag;
use crate::artifact_io::DiagnosticReport;
use crate::cache::{Cache, CacheAccess, CacheMode};
use crate::compile::compile_any_with_session;
use crate::diagnostics;
use crate::outcomes::{BuildOutcome, CheckOutcome};
use crate::parallel;

#[derive(Debug)]
pub struct Session {
    pub(crate) cache: Cache,
    pub(crate) cache_mode: CacheMode,
    pub(crate) jobs: usize,
    pub(crate) max_diagnostics: usize,
    pub(crate) deny_warnings: bool,
    custom_registry: Option<Arc<FrontendRegistry>>,
    /// Permit native-external imports at link time (whole-program `extern_imports`,
    /// AC-NATIVE-07). Set by `build_native_artifact` so `-L DIR -l LIB` native
    /// library symbols survive whole-program linking.
    pub(crate) native_extern: bool,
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
        self.max_diagnostics = max_diagnostics.clamp(1, utiny_base::MAX_DIAGNOSTICS_CAP);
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
        let allow_inserted = self
            .registry()
            .lookup_descriptor(&input.manifest.language_profile)
            .is_some_and(|d| d.allow_inserted_lex_spans);
        CacheAccess::with_jobs(
            &self.cache,
            input,
            self.cache_mode,
            self.jobs,
            allow_inserted,
        )
    }

    /// Type-checks and statically validates a project without generating an executable artifact.
    pub fn check(&self, input: &ProjectInput) -> CheckOutcome {
        self.check_with_mode(input, self.cache_mode)
    }

    pub fn check_with_mode(&self, input: &ProjectInput, mode: CacheMode) -> CheckOutcome {
        let allow_inserted = self
            .registry()
            .lookup_descriptor(&input.manifest.language_profile)
            .is_some_and(|d| d.allow_inserted_lex_spans);
        let mut cache = CacheAccess::with_jobs(&self.cache, input, mode, self.jobs, allow_inserted);
        let ws = match input.capture_workspace_with_registry(self.registry()) {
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
        let ssa_cfg = parallel::ssa_build_config_for_input(input, None);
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
            &ssa_cfg,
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

    /// Looks up a diagnostic explanation rule for `utiny --explain CODE`.
    pub fn explain(&self, id: &str, language_profile: Option<&str>) -> Option<ExplainRule> {
        let mut extra = self.registry().all_explain_rules();
        extra.extend(utiny_backend::registry::BackendRegistry::builtin().all_explain_rules());
        diagnostics::lookup_explain_rule(id, language_profile, &extra)
    }

    /// Returns all known diagnostic explain IDs registered across core and all SPI frontends.
    pub fn all_explain_ids(&self) -> Vec<String> {
        let mut extra = self.registry().all_explain_rules();
        extra.extend(utiny_backend::registry::BackendRegistry::builtin().all_explain_rules());
        diagnostics::build_explain_registry(&extra).all_ids()
    }
}

// --- graph ---

use utiny_base::diagnostic::Diagnostic;

use crate::analyze::workspace_utf8_map;
use crate::artifact_io::CommandError;
use crate::graph::{self, DependencyGraph};

impl Session {
    /// Builds the first-class dependency graph (`utiny.graph.v1`) for a project.
    pub fn graph(&self, input: &ProjectInput) -> Result<DependencyGraph, DiagnosticReport> {
        let ws = input
            .capture_workspace_with_registry(self.registry())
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
                let mut finalized = bag.finalize_with_options(&sources, self.deny_warnings());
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
}

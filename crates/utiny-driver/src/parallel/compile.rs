//! The wave-parallel v2 entry point: dependency extraction, schedule, waves
//! and the merged outcome.

use utiny_core::diagnostic::DiagnosticLimits;
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::source::Snapshot;
use utiny_core::workspace::WorkspaceSnapshot;
use utiny_frontends::facts::AnalysisFacts;
use utiny_frontends::spi::LanguageFrontend;
use utiny_ir::v2::VerifiedModuleIrV2;

use crate::cache::{CacheAccess, CacheMode};
use crate::query_layers::query_toolchain_id;

use super::pool::effective_jobs;
use super::schedule::build_unit_schedule;
use super::wave::{WaveInputs, run_waves};

pub(crate) struct ModularCompileOutcome {
    pub(crate) modules: Vec<VerifiedModuleIrV2>,
    #[allow(dead_code)]
    pub(crate) facts: AnalysisFacts,
    pub(crate) diagnostics: DiagnosticBag,
}

/// Language-agnostic wave-parallel compiler for any `LanguageFrontend` implementing
/// `CompilationMode::ModularV2` (e.g. `c11/0.3`, `minilang/0.1`, or future SPI frontends).
///
/// - Computes topological dependency waves via `frontend.extract_dependencies(ws)`
/// - Detects cycles (`E-DEP-CYCLE`) before compiling
/// - Compiles independent units within each wave in parallel via `rayon`
/// - Reuses cross-process persistent `v3/mod/` + `v3/iface/` cache with Early Cutoff
/// - Merges diagnostics, facts, and modules strictly in canonical sorted order so
///   `--jobs 1/2/4/8` produce byte-for-byte identical artifacts, diagnostics, and JSONL events.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_modular_v2_parallel(
    frontend: &dyn LanguageFrontend,
    ws: &WorkspaceSnapshot,
    snapshot: &Snapshot,
    profile: &str,
    target: &str,
    cache: &mut CacheAccess<'_>,
    jobs: usize,
    limits: DiagnosticLimits,
    collect_facts: bool,
) -> ModularCompileOutcome {
    let workers = effective_jobs(jobs);
    cache.reuse.jobs = workers;
    let shared_cache = cache.shared_cache();
    let mode = cache.mode();

    // P4.2b: register the toolchain identity and every captured source
    // fingerprint before the waves run, so Hir lookups can assert all deps.
    if let Some(queries) = cache.queries() {
        queries.set_toolchain(&query_toolchain_id(cache.project_input()));
        for file in &ws.snapshot.files {
            queries.set_source(&file.logical_path, &file.bytes);
        }
    }

    let mut total_bag = DiagnosticBag::new(limits);
    let mut total_facts = AnalysisFacts::default();

    let dep_graph = match frontend.extract_dependencies(ws) {
        Ok(g) => g,
        Err(bag) => {
            total_bag.merge(bag);
            return ModularCompileOutcome {
                modules: Vec::new(),
                facts: total_facts,
                diagnostics: total_bag,
            };
        }
    };

    let Some((units_by_id, waves, module_deps)) =
        build_unit_schedule(frontend, ws, dep_graph, &mut total_bag)
    else {
        return ModularCompileOutcome {
            modules: Vec::new(),
            facts: total_facts,
            diagnostics: total_bag,
        };
    };

    let inputs = WaveInputs {
        frontend,
        ws,
        snapshot,
        profile,
        target,
        limits,
        collect_facts,
        workers,
        shared_cache,
        mode,
        queries: cache.queries(),
    };
    let mut verified_mods = run_waves(
        &inputs,
        &units_by_id,
        &module_deps,
        waves,
        cache,
        &mut total_bag,
        &mut total_facts,
    );

    if mode == CacheMode::Default {
        shared_cache.enforce_v3_quota();
    }

    verified_mods.sort_by(|a, b| a.module().module_id.cmp(&b.module().module_id));
    ModularCompileOutcome {
        modules: verified_mods,
        facts: total_facts,
        diagnostics: total_bag,
    }
}

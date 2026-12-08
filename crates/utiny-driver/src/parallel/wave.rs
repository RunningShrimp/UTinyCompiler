//! Wave scheduling: compile one wave in the pool, restore canonical order and
//! merge its results into the cache, facts and diagnostics of the whole run.

use std::collections::BTreeMap;

use rayon::prelude::*;
use utiny_core::diagnostic::DiagnosticLimits;
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::source::Snapshot;
use utiny_core::workspace::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_frontends::facts::AnalysisFacts;
use utiny_frontends::spi::LanguageFrontend;
use utiny_ir::v2::VerifiedModuleIrV2;

use crate::cache::{Cache, CacheAccess, CacheMode, ModuleReuseEntry};
use crate::query_layers::QueryLayers;

use super::pool::run_in_pool;
use super::unit::{UnitCompiler, UnitOutcome};

/// Everything a wave reads that the caller owns for the whole compilation.
pub(super) struct WaveInputs<'a> {
    pub(super) frontend: &'a dyn LanguageFrontend,
    pub(super) ws: &'a WorkspaceSnapshot,
    pub(super) snapshot: &'a Snapshot,
    pub(super) profile: &'a str,
    pub(super) target: &'a str,
    pub(super) limits: DiagnosticLimits,
    pub(super) collect_facts: bool,
    pub(super) workers: usize,
    pub(super) shared_cache: &'a Cache,
    pub(super) mode: CacheMode,
    pub(super) queries: Option<&'a QueryLayers>,
}

/// Runs every wave in order and returns the verified modules. Facts,
/// diagnostics and cache counters are merged into the caller's accumulators.
pub(super) fn run_waves(
    inputs: &WaveInputs<'_>,
    units_by_id: &BTreeMap<String, ModuleSnapshot>,
    module_deps: &BTreeMap<String, Vec<String>>,
    waves: Vec<Vec<String>>,
    cache: &mut CacheAccess<'_>,
    total_bag: &mut DiagnosticBag,
    total_facts: &mut AnalysisFacts,
) -> Vec<VerifiedModuleIrV2> {
    let mut dep_interfaces: BTreeMap<String, String> = BTreeMap::new();
    let mut dep_exports: BTreeMap<String, VerifiedModuleIrV2> = BTreeMap::new();
    let mut verified_mods: Vec<VerifiedModuleIrV2> = Vec::new();

    for wave in waves {
        let mut wave_ids = wave;
        wave_ids.sort();

        // Snapshot upstream maps for lock-free read sharing across wave workers
        let dep_interfaces_ref = &dep_interfaces;
        let dep_exports_ref = &dep_exports;

        let compiler = UnitCompiler {
            frontend: inputs.frontend,
            ws: inputs.ws,
            snapshot: inputs.snapshot,
            profile: inputs.profile,
            target: inputs.target,
            limits: inputs.limits,
            collect_facts: inputs.collect_facts,
            shared_cache: inputs.shared_cache,
            mode: inputs.mode,
            queries: inputs.queries,
            units_by_id,
            module_deps,
            dep_interfaces: dep_interfaces_ref,
            dep_exports: dep_exports_ref,
        };

        let mut results: Vec<UnitOutcome> = run_in_pool(inputs.workers, || {
            if inputs.workers <= 1 || wave_ids.len() <= 1 {
                wave_ids
                    .into_iter()
                    .map(|mid| compiler.compile_one(mid))
                    .collect()
            } else {
                wave_ids
                    .into_par_iter()
                    .map(|mid| compiler.compile_one(mid))
                    .collect()
            }
        });

        // Canonical sort by module_id ensures `--jobs 1 == 2 == 4 == 8` byte-for-byte
        results.sort_by(|a, b| a.module_id.cmp(&b.module_id));

        for out in results {
            record_reuse(
                cache,
                inputs.shared_cache,
                inputs.mode,
                inputs.profile,
                &out,
            );
            merge_unit(
                out,
                total_bag,
                total_facts,
                &mut dep_interfaces,
                &mut dep_exports,
                &mut verified_mods,
            );
        }
    }

    verified_mods
}

/// Updates the module-reuse counters and records this unit's reuse entry.
fn record_reuse(
    cache: &mut CacheAccess<'_>,
    shared_cache: &Cache,
    mode: CacheMode,
    profile: &str,
    out: &UnitOutcome,
) {
    let err_count = out.diagnostics.len();
    let mut reason = out.reason;
    if out.hit {
        cache.reuse.modules.hits += 1;
    } else if err_count == 0 {
        cache.reuse.modules.misses += 1;
        if mode == CacheMode::Default && !out.interface_digest.is_empty() {
            if let Some(prev) = shared_cache.load_v3_interface(profile, &out.module_id) {
                if prev.source_digest != out.source_digest
                    && prev.interface_digest == out.interface_digest
                {
                    cache.reuse.modules.early_cutoffs += 1;
                    reason = "early_cutoff_recompiled";
                }
            }
            shared_cache.store_v3_interface(
                profile,
                &out.module_id,
                &out.source_digest,
                &out.interface_digest,
            );
        }
    } else {
        cache.reuse.modules.misses += 1;
    }

    cache.reuse.modules.entries.push(ModuleReuseEntry {
        module_id: out.module_id.clone(),
        stage: "module",
        reason,
        interface_digest: out.interface_digest.clone(),
    });
}

/// Folds one unit's facts, diagnostics and module into the run totals, in the
/// canonical order the wave loop visits the units.
fn merge_unit(
    out: UnitOutcome,
    total_bag: &mut DiagnosticBag,
    total_facts: &mut AnalysisFacts,
    dep_interfaces: &mut BTreeMap<String, String>,
    dep_exports: &mut BTreeMap<String, VerifiedModuleIrV2>,
    verified_mods: &mut Vec<VerifiedModuleIrV2>,
) {
    total_facts.entities.extend(out.facts.entities);
    total_facts.references.extend(out.facts.references);
    total_bag.merge(out.diagnostics);

    if let Some(vm) = out.vmod {
        dep_interfaces.insert(out.module_id.clone(), out.interface_digest);
        dep_exports.insert(out.module_id, vm.clone());
        verified_mods.push(vm);
    }
}

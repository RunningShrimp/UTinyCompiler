use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rayon::prelude::*;
use utiny_core::diagnostic::{Diagnostic, DiagnosticLimits};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::source::Snapshot;
use utiny_core::workspace::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_frontends::facts::AnalysisFacts;
use utiny_frontends::go1::packages::{find_cycles, topo_layers_deps_first};
use utiny_frontends::spi::{LanguageFrontend, UnitCompileContext, UnitGranularity};
use utiny_ir::v2::{VerifiedModuleIrV2, verify_module_ir_v2};

use crate::cache::{CacheAccess, CacheMode, ModuleReuseEntry};

pub const MAX_JOBS: usize = 32;

pub fn effective_jobs(requested: usize) -> usize {
    if requested == 0 {
        std::thread::available_parallelism()
            .map(usize::from)
            .unwrap_or(1)
            .clamp(1, MAX_JOBS)
    } else {
        requested.clamp(1, MAX_JOBS)
    }
}

pub fn run_in_pool<T: Send>(jobs: usize, f: impl FnOnce() -> T + Send) -> T {
    let workers = effective_jobs(jobs);
    if workers <= 1 {
        return f();
    }
    match rayon::ThreadPoolBuilder::new().num_threads(workers).build() {
        Ok(pool) => pool.install(f),
        Err(_) => f(),
    }
}

type UnitSchedule = (
    BTreeMap<String, ModuleSnapshot>,
    Vec<Vec<String>>,
    BTreeMap<String, Vec<String>>,
);

pub(crate) struct ModularCompileOutcome {
    pub(crate) modules: Vec<VerifiedModuleIrV2>,
    #[allow(dead_code)]
    pub(crate) facts: AnalysisFacts,
    pub(crate) diagnostics: DiagnosticBag,
}

struct UnitOutcome {
    module_id: String,
    source_digest: String,
    interface_digest: String,
    vmod: Option<VerifiedModuleIrV2>,
    facts: AnalysisFacts,
    diagnostics: DiagnosticBag,
    hit: bool,
    reason: &'static str,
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

    // Build canonical compilation units according to frontend granularity (`PerModule` vs `PerFile`)
    let (units_by_id, waves, module_deps): UnitSchedule = match frontend.unit_granularity() {
        UnitGranularity::PerFile => {
            let mut map = BTreeMap::new();
            let mut wave = Vec::new();
            for f in &ws.snapshot.files {
                let mut inc_dirs = ws.include_dirs.clone();
                let mut defines = ws.defines.clone();
                if let Some(parent) = ws
                    .modules
                    .iter()
                    .find(|m| m.files.contains(&f.logical_path))
                {
                    inc_dirs.extend(parent.include_dirs.iter().cloned());
                    defines.extend(parent.defines.clone());
                }
                map.insert(
                    f.logical_path.clone(),
                    ModuleSnapshot {
                        module_id: f.logical_path.clone(),
                        dir: None,
                        files: vec![f.logical_path.clone()],
                        include_dirs: inc_dirs,
                        defines,
                    },
                );
                wave.push(f.logical_path.clone());
            }
            wave.sort();
            let waves = if wave.is_empty() {
                Vec::new()
            } else {
                vec![wave]
            };
            (map, waves, BTreeMap::new())
        }
        UnitGranularity::PerModule => {
            let mut map = BTreeMap::new();
            let mut mod_nodes = BTreeSet::new();
            for m in &ws.modules {
                mod_nodes.insert(m.module_id.clone());
                map.insert(m.module_id.clone(), m.clone());
            }
            let cycles = find_cycles(&mod_nodes, &dep_graph.module_deps);
            if !cycles.is_empty() {
                for cyc in &cycles {
                    let mut diag = Diagnostic::project_config(
                        "E-DEP-CYCLE",
                        format!("circular module dependency detected: {}", cyc.join(" -> ")),
                        "break the circular import between the listed modules",
                    );
                    diag.stage = "import".to_owned();
                    diag.anchor = Some(format!("cycle:{}", cyc.join("->")));
                    total_bag.push_boxed(diag);
                }
                return ModularCompileOutcome {
                    modules: Vec::new(),
                    facts: total_facts,
                    diagnostics: total_bag,
                };
            }
            let layers = topo_layers_deps_first(&mod_nodes, &dep_graph.module_deps);
            (map, layers, dep_graph.module_deps)
        }
    };

    let mut dep_interfaces: BTreeMap<String, String> = BTreeMap::new();
    let mut dep_exports: BTreeMap<String, VerifiedModuleIrV2> = BTreeMap::new();
    let mut verified_mods: Vec<VerifiedModuleIrV2> = Vec::new();

    for wave in waves {
        let mut wave_ids = wave;
        wave_ids.sort();

        // Snapshot upstream maps for lock-free read sharing across wave workers
        let dep_interfaces_ref = &dep_interfaces;
        let dep_exports_ref = &dep_exports;

        let compile_one = |mid: String| -> UnitOutcome {
            let Some(mod_snap) = units_by_id.get(&mid) else {
                return UnitOutcome {
                    module_id: mid,
                    source_digest: String::new(),
                    interface_digest: String::new(),
                    vmod: None,
                    facts: AnalysisFacts::default(),
                    diagnostics: DiagnosticBag::new(limits),
                    hit: false,
                    reason: "missing_unit",
                };
            };

            // Filter direct dependency interfaces for this unit's Early Cutoff key
            let mut my_dep_ifaces = BTreeMap::new();
            if let Some(deps) = module_deps.get(&mid) {
                for dep_id in deps {
                    if let Some(iface) = dep_interfaces_ref.get(dep_id) {
                        my_dep_ifaces.insert(dep_id.clone(), iface.clone());
                    }
                }
            }

            let key_input = match frontend.prepare_unit_key(ws, mod_snap, &my_dep_ifaces) {
                Ok(k) => k,
                Err(bag) => {
                    return UnitOutcome {
                        module_id: mid,
                        source_digest: String::new(),
                        interface_digest: String::new(),
                        vmod: None,
                        facts: AnalysisFacts::default(),
                        diagnostics: bag,
                        hit: false,
                        reason: "prepare_error",
                    };
                }
            };

            let mod_key = shared_cache.v3_module_key(
                profile,
                target,
                &mod_snap.module_id,
                &key_input.cache_key_material,
            );

            if mode == CacheMode::Default && !collect_facts {
                if let Some((vmod, cached_warnings, reason)) = shared_cache.load_v3_module(&mod_key)
                {
                    let iface = vmod.module().interface_digest.clone();
                    let mut cached_bag = DiagnosticBag::new(limits);
                    for w in cached_warnings {
                        cached_bag.push(w);
                    }
                    return UnitOutcome {
                        module_id: mid,
                        source_digest: key_input.source_digest,
                        interface_digest: iface,
                        vmod: Some(vmod),
                        facts: AnalysisFacts::default(),
                        diagnostics: cached_bag,
                        hit: true,
                        reason,
                    };
                }
            }

            let ctx = UnitCompileContext {
                workspace: ws,
                module: mod_snap,
                target,
                snapshot_id: &snapshot.id,
                dep_interfaces: &my_dep_ifaces,
                dep_exports: dep_exports_ref,
                collect_facts,
                limits,
            };
            let out = frontend.compile_unit(&ctx);
            let mut unit_bag = out.diagnostics;
            let mut vmod_opt = None;
            if !unit_bag.has_errors() {
                if let Some(mod_ir) = out.module_ir {
                    match verify_module_ir_v2(mod_ir) {
                        Ok(vm) => {
                            if mode == CacheMode::Default {
                                let warnings: Vec<_> = unit_bag
                                    .items()
                                    .iter()
                                    .filter(|d| d.is_warning())
                                    .cloned()
                                    .collect();
                                shared_cache.store_v3_module(&mod_key, &vm, &warnings);
                            }
                            vmod_opt = Some(vm);
                        }
                        Err(diag) => {
                            unit_bag.push_boxed(diag);
                        }
                    }
                }
            }

            let iface = vmod_opt
                .as_ref()
                .map(|m| m.module().interface_digest.clone())
                .unwrap_or(out.interface_digest);

            UnitOutcome {
                module_id: mid,
                source_digest: if out.source_digest.is_empty() {
                    key_input.source_digest
                } else {
                    out.source_digest
                },
                interface_digest: iface,
                vmod: vmod_opt,
                facts: out.facts,
                diagnostics: unit_bag,
                hit: false,
                reason: if mode == CacheMode::Full {
                    "forced_full"
                } else {
                    "new_key"
                },
            }
        };

        let mut results: Vec<UnitOutcome> = run_in_pool(workers, || {
            if workers <= 1 || wave_ids.len() <= 1 {
                wave_ids.into_iter().map(compile_one).collect()
            } else {
                wave_ids.into_par_iter().map(compile_one).collect()
            }
        });

        // Canonical sort by module_id ensures `--jobs 1 == 2 == 4 == 8` byte-for-byte
        results.sort_by(|a, b| a.module_id.cmp(&b.module_id));

        for out in results {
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

            total_facts.entities.extend(out.facts.entities);
            total_facts.references.extend(out.facts.references);
            total_bag.merge(out.diagnostics);

            if let Some(vm) = out.vmod {
                dep_interfaces.insert(out.module_id.clone(), out.interface_digest);
                dep_exports.insert(out.module_id, vm.clone());
                verified_mods.push(vm);
            }
        }
    }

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

/// Records package-level `InterfaceDigest` entries for `WholeProjectV2` frontends
/// that produce multi-package interfaces (e.g. `go1/0.3`).
pub(crate) fn record_package_interfaces(
    profile: &str,
    package_interfaces: &BTreeMap<String, (String, String)>,
    cache: &mut CacheAccess<'_>,
) {
    let shared_cache = cache.shared_cache();
    let mode = cache.mode();
    for (mid, (src_digest, iface_digest)) in package_interfaces {
        if mode == CacheMode::Full {
            cache.reuse.modules.misses += 1;
            cache.reuse.modules.entries.push(ModuleReuseEntry {
                module_id: mid.clone(),
                stage: "package",
                reason: "forced_full",
                interface_digest: iface_digest.clone(),
            });
            continue;
        }
        let prev = shared_cache.load_v3_interface(profile, mid);
        let (hit, reason) = match prev {
            Some(ref p) if p.source_digest == *src_digest => (true, "interface_hit"),
            Some(ref p)
                if p.source_digest != *src_digest && p.interface_digest == *iface_digest =>
            {
                cache.reuse.modules.early_cutoffs += 1;
                (false, "early_cutoff_recompiled")
            }
            _ => (false, "new_key"),
        };
        if hit {
            cache.reuse.modules.hits += 1;
        } else {
            cache.reuse.modules.misses += 1;
            shared_cache.store_v3_interface(profile, mid, src_digest, iface_digest);
        }
        cache.reuse.modules.entries.push(ModuleReuseEntry {
            module_id: mid.clone(),
            stage: "package",
            reason,
            interface_digest: iface_digest.clone(),
        });
    }
    if mode == CacheMode::Default && !package_interfaces.is_empty() {
        shared_cache.enforce_v3_quota();
    }
}

#[allow(dead_code)]
fn _assert_send_sync(_: Arc<crate::cache::Cache>) {}

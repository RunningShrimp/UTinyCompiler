//! Language-agnostic wave-parallel compilation of `ModularV2` frontends.

use crate::cache::Cache;
use crate::cache::CacheAccess;
use crate::cache::CacheMode;
use crate::cache::ModuleReuseEntry;
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic::DiagnosticLimits;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::source::Snapshot;
use utiny_base::workspace_model::ModuleSnapshot;
use utiny_base::workspace_model::WorkspaceSnapshot;
use utiny_frontends::facts::AnalysisFacts;
use utiny_frontends::graph::find_cycles;
use utiny_frontends::graph::topo_layers_deps_first;
use utiny_frontends::registry::FrontendRegistry;
use utiny_frontends::spi::CompilationMode;
use utiny_frontends::spi::FrontendDependencyGraph;
use utiny_frontends::spi::FrontendSsaUnitOutput;
use utiny_frontends::spi::FrontendUnitOutput;
use utiny_frontends::spi::LanguageFrontend;
use utiny_frontends::spi::SsaUnitCompileContext;
use utiny_frontends::spi::SsaUnitCompiler as SpiSsaUnitCompiler;
use utiny_frontends::spi::UnitCacheInput;
use utiny_frontends::spi::UnitCompileContext;
use utiny_frontends::spi::UnitCompiler as SpiUnitCompiler;
use utiny_frontends::spi::UnitGranularity;
use utiny_ir::ssa::{SsaModule, Verified};
use utiny_ir::v2::VerifiedLibraryArchive;
use utiny_ir::v2::VerifiedModuleIrV2;
use utiny_ir::v2::verify_module_ir_v2;

use std::sync::Arc;

#[allow(dead_code)]
fn _assert_send_sync(_: Arc<crate::cache::Cache>) {}

// --- compile ---
// The wave-parallel v2 entry point: dependency extraction, schedule, waves
// and the merged outcome.

pub(crate) struct ModularCompileOutcome {
    pub(crate) modules: Vec<VerifiedModuleIrV2>,
    #[allow(dead_code)]
    pub(crate) facts: AnalysisFacts,
    pub(crate) diagnostics: DiagnosticBag,
}

/// Language-agnostic wave-parallel compiler for any `LanguageFrontend` implementing
/// `CompilationMode::ModularV2` + `UnitCompiler`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_modular_v2_parallel(
    frontend: &dyn LanguageFrontend,
    unit_compiler: &dyn SpiUnitCompiler,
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
        unit_compiler,
        ws,
        snapshot,
        profile,
        target,
        limits,
        collect_facts,
        workers,
        shared_cache,
        mode,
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

// --- mixed ---
// Mixed-language modular compilation: compile each language group with its
// own frontend, then let the linker join the modules through utiny.abi.v1.
//
// A schema_version 2 workspace may carry several language profiles. The main
// pipeline still resolves one frontend from the workspace entry profile; this
// module is the extra step for the remaining profiles. Every module belongs to
// exactly one group keyed by its resolved profile, groups compile with the
// normal wave-parallel pipeline restricted to that group's modules and source
// files (so per-file frontends never see another language's file), and the
// merged verified modules stay in canonical module_id order.

/// True when at least one module resolves to a profile other than the workspace
/// entry profile. A single-profile workspace keeps the byte-identical old path.
pub(crate) fn is_mixed_workspace(ws: &WorkspaceSnapshot, entry_profile: &str) -> bool {
    let entry_canon = utiny_frontends::profiles::canonical_profile(entry_profile).0;
    ws.modules.iter().any(|m| {
        !m.language_profile.is_empty()
            && utiny_frontends::profiles::canonical_profile(&m.language_profile).0 != entry_canon
    })
}

#[derive(Debug, Clone)]
pub(crate) struct SsaBuildConfig {
    pub(crate) target_triple: String,
    pub(crate) sysroot: Option<String>,
    pub(crate) freestanding: bool,
    pub(crate) opt_level: u8,
    pub(crate) debug: bool,
    pub(crate) safety_checks: bool,
    pub(crate) sanitizers: Vec<String>,
    pub(crate) toolchain_fp: String,
}

impl Default for SsaBuildConfig {
    fn default() -> Self {
        Self {
            target_triple: host_default_triple().to_owned(),
            sysroot: None,
            freestanding: false,
            opt_level: 0,
            debug: false,
            safety_checks: true,
            sanitizers: Vec::new(),
            toolchain_fp: String::new(),
        }
    }
}

pub(crate) fn host_default_triple() -> &'static str {
    if cfg!(all(target_arch = "x86_64", target_os = "linux")) {
        "x86_64-unknown-linux-gnu"
    } else if cfg!(all(target_arch = "aarch64", target_os = "linux")) {
        "aarch64-unknown-linux-gnu"
    } else if cfg!(all(target_arch = "aarch64", target_os = "macos")) {
        "aarch64-apple-darwin"
    } else {
        "x86_64-unknown-linux-gnu"
    }
}

pub(crate) struct SsaModularCompileOutcome {
    pub(crate) modules: Vec<SsaModule<Verified>>,
    pub(crate) diagnostics: DiagnosticBag,
}

pub(crate) struct MixedModularCompileOutcome {
    pub(crate) v2_modules: Vec<VerifiedModuleIrV2>,
    pub(crate) ssa_modules: Vec<SsaModule<Verified>>,
    #[allow(dead_code)]
    pub(crate) facts: AnalysisFacts,
    pub(crate) diagnostics: DiagnosticBag,
}

struct NoopDbHooks;

impl utiny_db::CompilerHooks for NoopDbHooks {
    fn parse_unit(
        &self,
        _source: &[u8],
        closure_digest: [u8; 32],
    ) -> utiny_db::TrackedOutput<Vec<u8>> {
        utiny_db::TrackedOutput {
            value: None,
            diagnostics: Vec::new(),
            interface_digest: closure_digest,
        }
    }

    fn compile_unit_ir(
        &self,
        _parsed: &[u8],
        interface_digest: [u8; 32],
        _flags_digest: [u8; 32],
    ) -> utiny_db::TrackedOutput<Vec<u8>> {
        utiny_db::TrackedOutput {
            value: None,
            diagnostics: Vec::new(),
            interface_digest,
        }
    }

    fn emit_object(
        &self,
        _ir: &[u8],
        interface_digest: [u8; 32],
        _target_triple: &str,
    ) -> utiny_db::TrackedOutput<Vec<u8>> {
        utiny_db::TrackedOutput {
            value: None,
            diagnostics: Vec::new(),
            interface_digest,
        }
    }
}

/// Wave-parallel compiler for any `LanguageFrontend` implementing
/// `CompilationMode::ModularSsaV3` + `SsaUnitCompiler`, backed by `utiny-db`
/// Salsa unit keys and atomic `.utenv` disk caching.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_modular_ssa_v3_parallel(
    frontend: &dyn LanguageFrontend,
    unit_compiler: &dyn SpiSsaUnitCompiler,
    ws: &WorkspaceSnapshot,
    snapshot: &Snapshot,
    profile: &str,
    ssa_cfg: &SsaBuildConfig,
    cache: &mut CacheAccess<'_>,
    jobs: usize,
    limits: DiagnosticLimits,
) -> SsaModularCompileOutcome {
    let workers = effective_jobs(jobs);
    cache.reuse.jobs = workers;
    let shared_cache = cache.shared_cache();
    let mode = cache.mode();

    let mut total_bag = DiagnosticBag::new(limits);
    let dep_graph = match frontend.extract_dependencies(ws) {
        Ok(g) => g,
        Err(bag) => {
            total_bag.merge(bag);
            return SsaModularCompileOutcome {
                modules: Vec::new(),
                diagnostics: total_bag,
            };
        }
    };

    let Some((units_by_id, waves, module_deps)) =
        build_unit_schedule(frontend, ws, dep_graph, &mut total_bag)
    else {
        return SsaModularCompileOutcome {
            modules: Vec::new(),
            diagnostics: total_bag,
        };
    };

    // Build Salsa inputs once per compilation for deterministic unit_cache_key computation.
    let db = utiny_db::CompilationDb::new(Arc::new(NoopDbHooks));
    let mut header_inputs = Vec::with_capacity(ws.headers.len());
    for h in &ws.headers {
        header_inputs.push(utiny_db::HeaderInput::new(
            &db,
            h.logical_path.clone(),
            h.bytes.clone(),
        ));
    }
    let mut source_inputs_by_path: BTreeMap<String, utiny_db::SourceInput> = BTreeMap::new();
    let mut all_source_inputs = Vec::with_capacity(ws.snapshot.files.len());
    for f in &ws.snapshot.files {
        let inp = utiny_db::SourceInput::new(&db, f.logical_path.clone(), f.bytes.clone());
        source_inputs_by_path.insert(f.logical_path.clone(), inp);
        all_source_inputs.push(inp);
    }
    let mut sorted_defines: Vec<(String, Option<String>)> = ws
        .defines
        .iter()
        .map(|(k, v)| (k.clone(), Some(v.clone())))
        .collect();
    sorted_defines.sort();
    let flags_input = utiny_db::FlagsInput::new(
        &db,
        profile.to_owned(),
        ssa_cfg.target_triple.clone(),
        sorted_defines,
        ws.include_dirs.clone(),
        ws.forced_includes.clone(),
        ssa_cfg.opt_level,
        ssa_cfg.debug,
        ssa_cfg.safety_checks,
        ssa_cfg.sanitizers.clone(),
        ssa_cfg.toolchain_fp.clone(),
    );
    let ws_input =
        utiny_db::WorkspaceInput::new(&db, all_source_inputs, header_inputs, flags_input);

    let shared_state = frontend.create_shared_state();
    let shared_state_ref = shared_state.as_deref();
    let mut dep_interfaces: BTreeMap<String, String> = BTreeMap::new();
    let mut verified_mods: Vec<SsaModule<Verified>> = Vec::new();

    struct SsaUnitJob {
        module_id: String,
        salsa_key: String,
    }

    struct SsaUnitOutcome {
        module_id: String,
        source_digest: String,
        interface_digest: String,
        module: Option<SsaModule<Verified>>,
        diagnostics: DiagnosticBag,
        hit: bool,
        reason: &'static str,
    }

    for wave in waves {
        let mut wave_ids = wave;
        wave_ids.sort();
        let jobs_vec: Vec<SsaUnitJob> = wave_ids
            .into_iter()
            .map(|mid| {
                let mut dep_buf = Vec::new();
                if let Some(deps) = module_deps.get(&mid) {
                    for dep_id in deps {
                        if let Some(iface) = dep_interfaces.get(dep_id) {
                            dep_buf.extend_from_slice(&(dep_id.len() as u64).to_be_bytes());
                            dep_buf.extend_from_slice(dep_id.as_bytes());
                            dep_buf.extend_from_slice(&(iface.len() as u64).to_be_bytes());
                            dep_buf.extend_from_slice(iface.as_bytes());
                        }
                    }
                }
                let dep_digest = utiny_base::hash::blake3_digest(&dep_buf);
                let salsa_key = units_by_id
                    .get(&mid)
                    .and_then(|u| u.files.first())
                    .and_then(|f| source_inputs_by_path.get(f))
                    .map(|&src| utiny_db::unit_cache_key(&db, src, ws_input, dep_digest).clone())
                    .unwrap_or_else(|| utiny_base::hash::blake3_hex(mid.as_bytes()));
                SsaUnitJob {
                    module_id: mid,
                    salsa_key,
                }
            })
            .collect();

        let dep_interfaces_ref = &dep_interfaces;
        let compile_one = |job: SsaUnitJob| -> SsaUnitOutcome {
            let mid = job.module_id;
            let Some(mod_snap) = units_by_id.get(&mid) else {
                return SsaUnitOutcome {
                    module_id: mid,
                    source_digest: String::new(),
                    interface_digest: String::new(),
                    module: None,
                    diagnostics: DiagnosticBag::new(limits),
                    hit: false,
                    reason: "missing_unit",
                };
            };
            let mut my_dep_ifaces = BTreeMap::new();
            if let Some(deps) = module_deps.get(&mid) {
                for dep_id in deps {
                    if let Some(iface) = dep_interfaces_ref.get(dep_id) {
                        my_dep_ifaces.insert(dep_id.clone(), iface.clone());
                    }
                }
            }
            let key_input = match unit_compiler.prepare_ssa_unit_key(
                ws,
                mod_snap,
                &ssa_cfg.target_triple,
                ssa_cfg.sysroot.as_deref(),
                &my_dep_ifaces,
            ) {
                Ok(k) => k,
                Err(bag) => {
                    return SsaUnitOutcome {
                        module_id: mid,
                        source_digest: String::new(),
                        interface_digest: String::new(),
                        module: None,
                        diagnostics: bag,
                        hit: false,
                        reason: "prepare_error",
                    };
                }
            };
            let cache_key = shared_cache.ssa_v3_unit_key(
                profile,
                &ssa_cfg.target_triple,
                &mid,
                &job.salsa_key,
                &key_input.cache_key_material,
            );
            if mode == CacheMode::Default {
                if let Some((vmod, iface, cached_warnings, reason)) =
                    shared_cache.load_ssa_v3_unit(&cache_key)
                {
                    let mut cached_bag = DiagnosticBag::new(limits);
                    for w in cached_warnings {
                        cached_bag.push(w);
                    }
                    return SsaUnitOutcome {
                        module_id: mid,
                        source_digest: key_input.source_digest,
                        interface_digest: iface,
                        module: Some(vmod),
                        diagnostics: cached_bag,
                        hit: true,
                        reason,
                    };
                }
            }
            let ctx = SsaUnitCompileContext {
                workspace: ws,
                module: mod_snap,
                target_triple: &ssa_cfg.target_triple,
                sysroot: ssa_cfg.sysroot.as_deref(),
                freestanding: ssa_cfg.freestanding,
                snapshot_id: &snapshot.id,
                dep_interfaces: &my_dep_ifaces,
                shared_state: shared_state_ref,
                limits,
            };
            let out: FrontendSsaUnitOutput = unit_compiler.compile_ssa_unit(&ctx);
            if mode == CacheMode::Default && !out.diagnostics.has_errors() {
                if let Some(ref vmod) = out.module {
                    let warnings: Vec<_> = out
                        .diagnostics
                        .items()
                        .iter()
                        .filter(|d| d.is_warning())
                        .cloned()
                        .collect();
                    shared_cache.store_ssa_v3_unit(
                        &cache_key,
                        vmod,
                        &out.interface_digest,
                        &out.included_files,
                        &warnings,
                    );
                }
            }
            SsaUnitOutcome {
                module_id: mid,
                source_digest: if out.source_digest.is_empty() {
                    key_input.source_digest
                } else {
                    out.source_digest
                },
                interface_digest: out.interface_digest,
                module: out.module,
                diagnostics: out.diagnostics,
                hit: false,
                reason: if mode == CacheMode::Full {
                    "forced_full"
                } else {
                    "new_key"
                },
            }
        };

        let mut results: Vec<SsaUnitOutcome> = run_in_pool(workers, || {
            if workers <= 1 || jobs_vec.len() <= 1 {
                jobs_vec.into_iter().map(compile_one).collect()
            } else {
                jobs_vec.into_par_iter().map(compile_one).collect()
            }
        });

        results.sort_by(|a, b| a.module_id.cmp(&b.module_id));
        for out in results {
            let mut reason = out.reason;
            if out.hit {
                cache.reuse.modules.hits += 1;
            } else if !out.diagnostics.has_errors() {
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
            total_bag.merge(out.diagnostics);
            if let Some(vm) = out.module {
                dep_interfaces.insert(out.module_id, out.interface_digest);
                verified_mods.push(vm);
            }
        }
    }

    verified_mods.sort_by(|a, b| a.module_id().cmp(b.module_id()));
    SsaModularCompileOutcome {
        modules: verified_mods,
        diagnostics: total_bag,
    }
}

/// Compiles every language group of a mixed workspace (`ModularV2` + `ModularSsaV3`)
/// and merges the results in canonical `module_id` order.
///
/// Any profile whose frontend is neither `ModularV2` nor `ModularSsaV3` is
/// rejected with `E-ABI-MIXED-UNSUPPORTED` before any group compiles.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_mixed_modular_parallel(
    registry: &FrontendRegistry,
    ws: &WorkspaceSnapshot,
    entry_profile: &str,
    target: &str,
    ssa_cfg: &SsaBuildConfig,
    cache: &mut CacheAccess<'_>,
    jobs: usize,
    limits: DiagnosticLimits,
    collect_facts: bool,
) -> MixedModularCompileOutcome {
    let mut groups: BTreeMap<&str, Vec<ModuleSnapshot>> = BTreeMap::new();
    for module in &ws.modules {
        let profile = if module.language_profile.is_empty() {
            entry_profile
        } else {
            module.language_profile.as_str()
        };
        groups.entry(profile).or_default().push(module.clone());
    }

    let mut total_bag = DiagnosticBag::new(limits);
    for (profile, modules) in &groups {
        match registry.get(profile) {
            None => total_bag.push_boxed(unknown_profile(profile)),
            Some(frontend) => match frontend.compilation_mode() {
                CompilationMode::ModularSsaV3 if frontend.as_ssa_unit_compiler().is_some() => {}
                CompilationMode::ModularV2 if frontend.as_unit_compiler().is_some() => {
                    let group_ws = group_workspace(ws, modules);
                    if !frontend.supports_modular_workspace(&group_ws) {
                        total_bag.push_boxed(unsupported_profile(profile, modules));
                    }
                }
                _ => {
                    total_bag.push_boxed(unsupported_profile(profile, modules));
                }
            },
        }
    }

    let mut facts = AnalysisFacts::default();
    let mut v2_modules: Vec<VerifiedModuleIrV2> = Vec::new();
    let mut ssa_modules: Vec<SsaModule<Verified>> = Vec::new();
    if !total_bag.has_errors() {
        for (profile, group_modules) in &groups {
            let Some(frontend) = registry.get(profile) else {
                continue;
            };
            let group_ws = group_workspace(ws, group_modules);
            match frontend.compilation_mode() {
                CompilationMode::ModularSsaV3 => {
                    let Some(ssa_compiler) = frontend.as_ssa_unit_compiler() else {
                        continue;
                    };
                    let outcome = compile_modular_ssa_v3_parallel(
                        frontend.as_ref(),
                        ssa_compiler,
                        &group_ws,
                        &group_ws.snapshot,
                        profile,
                        ssa_cfg,
                        cache,
                        jobs,
                        limits,
                    );
                    ssa_modules.extend(outcome.modules);
                    total_bag.merge(outcome.diagnostics);
                }
                CompilationMode::ModularV2 => {
                    let Some(unit_compiler) = frontend.as_unit_compiler() else {
                        continue;
                    };
                    let outcome = compile_modular_v2_parallel(
                        frontend.as_ref(),
                        unit_compiler,
                        &group_ws,
                        &group_ws.snapshot,
                        profile,
                        target,
                        cache,
                        jobs,
                        limits,
                        collect_facts,
                    );
                    v2_modules.extend(outcome.modules);
                    facts.entities.extend(outcome.facts.entities);
                    facts.references.extend(outcome.facts.references);
                    total_bag.merge(outcome.diagnostics);
                }
                CompilationMode::WholeProjectV2 => {}
            }
        }
    }

    v2_modules.sort_by(|a, b| a.module().module_id.cmp(&b.module().module_id));
    ssa_modules.sort_by(|a, b| a.module_id().cmp(b.module_id()));
    MixedModularCompileOutcome {
        v2_modules,
        ssa_modules,
        facts,
        diagnostics: total_bag,
    }
}

/// Union of the stdlib archives of every modular profile in the workspace,
/// deterministically ordered and deduplicated by (name, archive digest).
pub(crate) fn mixed_stdlib_archives(
    registry: &FrontendRegistry,
    ws: &WorkspaceSnapshot,
    entry_profile: &str,
) -> Vec<&'static VerifiedLibraryArchive> {
    let mut profiles: BTreeSet<&str> = BTreeSet::new();
    profiles.insert(entry_profile);
    for module in &ws.modules {
        if !module.language_profile.is_empty() {
            profiles.insert(module.language_profile.as_str());
        }
    }
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut archives = Vec::new();
    for profile in profiles {
        let Some(frontend) = registry.get(profile) else {
            continue;
        };
        if frontend.compilation_mode() != CompilationMode::ModularV2 {
            continue;
        }
        for archive in frontend.stdlib_archives(ws) {
            if seen.insert((archive.name.clone(), archive.archive_digest.clone())) {
                archives.push(archive);
            }
        }
    }
    archives
}

/// A workspace narrowed to one language group: only that group's modules and
/// source files, while headers, include dirs, defines and the stdlib switch
/// stay workspace-wide so cross-language headers keep resolving.
fn group_workspace(ws: &WorkspaceSnapshot, modules: &[ModuleSnapshot]) -> WorkspaceSnapshot {
    let wanted: BTreeSet<&str> = modules
        .iter()
        .flat_map(|m| m.files.iter().map(String::as_str))
        .collect();
    let files = ws
        .snapshot
        .files
        .iter()
        .filter(|f| wanted.contains(f.logical_path.as_str()))
        .cloned()
        .collect();
    WorkspaceSnapshot {
        snapshot: Snapshot {
            id: ws.snapshot.id.clone(),
            files,
            diagnostics: ws.snapshot.diagnostics.clone(),
        },
        discovery: ws.discovery,
        module_path: ws.module_path.clone(),
        modules: modules.to_vec(),
        headers: ws.headers.clone(),
        include_dirs: ws.include_dirs.clone(),
        defines: ws.defines.clone(),
        stdlib: ws.stdlib,
        entry_module: ws.entry_module.clone(),
        forced_includes: ws.forced_includes.clone(),
        language_standard: ws.language_standard.clone(),
    }
}

fn unknown_profile(profile: &str) -> Box<Diagnostic> {
    Diagnostic::project_config(
        "E-PROJECT-UNKNOWN-PROFILE",
        format!("unsupported language profile in mixed workspace: {profile}"),
        "register a frontend for every module profile",
    )
}

fn unsupported_profile(profile: &str, modules: &[ModuleSnapshot]) -> Box<Diagnostic> {
    let mut ids: Vec<&str> = modules.iter().map(|m| m.module_id.as_str()).collect();
    ids.sort_unstable();
    let mut diag = Diagnostic::project_config(
        "E-ABI-MIXED-UNSUPPORTED",
        format!(
            "mixed workspace module(s) {} use profile {profile:?}, whose frontend is not module-compilable (ABI-BOUND-16)",
            ids.join(", ")
        ),
        "mixed workspaces need ModularSsaV3/ModularV2 frontends (c, c11/0.3, c23/0.4, cpp20/0.1, rust2024/0.1, go1/0.3); expose a whole-project frontend through a C ABI static library instead",
    );
    diag.stage = "module_load".to_owned();
    diag.anchor = Some(format!("mixed:{profile}"));
    diag
}

// --- package_interfaces ---
// Package-level `InterfaceDigest` reuse records for `WholeProjectV2` frontends.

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

// --- pool ---
// The size of the wave worker pool and the one-shot pool installation.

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

// --- schedule ---
// Canonical compilation units: one unit per file, or one per module.

type UnitSchedule = (
    BTreeMap<String, ModuleSnapshot>,
    Vec<Vec<String>>,
    BTreeMap<String, Vec<String>>,
);

/// Builds the unit table and its dependency waves. A cycle in the module graph
/// is reported into `total_bag` and yields `None` (the caller stops there).
fn build_unit_schedule(
    frontend: &dyn LanguageFrontend,
    ws: &WorkspaceSnapshot,
    dep_graph: FrontendDependencyGraph,
    total_bag: &mut DiagnosticBag,
) -> Option<UnitSchedule> {
    // Build canonical compilation units according to frontend granularity (`PerModule` vs `PerFile`)
    match frontend.unit_granularity() {
        UnitGranularity::PerFile => Some(per_file_schedule(ws)),
        UnitGranularity::PerModule => per_module_schedule(ws, dep_graph, total_bag),
    }
}

fn per_file_schedule(ws: &WorkspaceSnapshot) -> UnitSchedule {
    let mut map = BTreeMap::new();
    let mut wave = Vec::new();
    for f in &ws.snapshot.files {
        let mut inc_dirs = ws.include_dirs.clone();
        let mut defines = ws.defines.clone();
        let parent = ws
            .modules
            .iter()
            .find(|m| m.files.contains(&f.logical_path));
        if let Some(parent) = parent {
            inc_dirs.extend(parent.include_dirs.iter().cloned());
            defines.extend(parent.defines.clone());
        }
        map.insert(
            f.logical_path.clone(),
            ModuleSnapshot {
                module_id: f.logical_path.clone(),
                language_profile: parent
                    .map(|m| m.language_profile.clone())
                    .unwrap_or_default(),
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

fn per_module_schedule(
    ws: &WorkspaceSnapshot,
    dep_graph: FrontendDependencyGraph,
    total_bag: &mut DiagnosticBag,
) -> Option<UnitSchedule> {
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
        return None;
    }
    let layers = topo_layers_deps_first(&mod_nodes, &dep_graph.module_deps);
    Some((map, layers, dep_graph.module_deps))
}

// --- unit ---
// One compilation unit: the Early Cutoff lookup, the SPI compile call and the
// verification that turns a `FrontendUnitOutput` into a `UnitOutcome`.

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

/// The shared state one wave hands to its workers; everything here is
/// read-only, so the workers share it without locks.
struct UnitCompiler<'a> {
    unit_compiler: &'a dyn SpiUnitCompiler,
    ws: &'a WorkspaceSnapshot,
    snapshot: &'a Snapshot,
    profile: &'a str,
    target: &'a str,
    limits: DiagnosticLimits,
    collect_facts: bool,
    shared_cache: &'a Cache,
    mode: CacheMode,
    units_by_id: &'a BTreeMap<String, ModuleSnapshot>,
    module_deps: &'a BTreeMap<String, Vec<String>>,
    dep_interfaces: &'a BTreeMap<String, String>,
    dep_exports: &'a BTreeMap<String, VerifiedModuleIrV2>,
}

impl UnitCompiler<'_> {
    /// Looks the unit up, builds its Early Cutoff key and returns the cached
    /// module when one valid entry exists; otherwise compiles it fresh.
    fn compile_one(&self, mid: String) -> UnitOutcome {
        let Some(mod_snap) = self.units_by_id.get(&mid) else {
            return UnitOutcome {
                module_id: mid,
                source_digest: String::new(),
                interface_digest: String::new(),
                vmod: None,
                facts: AnalysisFacts::default(),
                diagnostics: DiagnosticBag::new(self.limits),
                hit: false,
                reason: "missing_unit",
            };
        };

        // Filter direct dependency interfaces for this unit's Early Cutoff key
        let mut my_dep_ifaces = BTreeMap::new();
        if let Some(deps) = self.module_deps.get(&mid) {
            for dep_id in deps {
                if let Some(iface) = self.dep_interfaces.get(dep_id) {
                    my_dep_ifaces.insert(dep_id.clone(), iface.clone());
                }
            }
        }

        let key_input = match self
            .unit_compiler
            .prepare_unit_key(self.ws, mod_snap, &my_dep_ifaces)
        {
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

        let mod_key = self.shared_cache.v3_module_key(
            self.profile,
            self.target,
            &mod_snap.module_id,
            &key_input.cache_key_material,
        );

        if self.mode == CacheMode::Default && !self.collect_facts {
            if let Some((vmod, cached_warnings, reason)) =
                self.shared_cache.load_v3_module(&mod_key)
            {
                let iface = vmod.module().interface_digest.clone();
                let mut cached_bag = DiagnosticBag::new(self.limits);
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
            workspace: self.ws,
            module: mod_snap,
            target: self.target,
            snapshot_id: &self.snapshot.id,
            dep_interfaces: &my_dep_ifaces,
            dep_exports: self.dep_exports,
            collect_facts: self.collect_facts,
            limits: self.limits,
        };
        let out = self.unit_compiler.compile_unit(&ctx);
        self.finish_outcome(mid, key_input, mod_key, out)
    }

    /// Verifies the module IR, stores a successful v3 entry and packages the
    /// SPI output into the canonical per-unit record.
    fn finish_outcome(
        &self,
        mid: String,
        key_input: UnitCacheInput,
        mod_key: String,
        out: FrontendUnitOutput,
    ) -> UnitOutcome {
        let mut unit_bag = out.diagnostics;
        let mut vmod_opt = None;
        if !unit_bag.has_errors() {
            if let Some(mod_ir) = out.module_ir {
                match verify_module_ir_v2(mod_ir) {
                    Ok(vm) => {
                        if self.mode == CacheMode::Default {
                            let warnings: Vec<_> = unit_bag
                                .items()
                                .iter()
                                .filter(|d| d.is_warning())
                                .cloned()
                                .collect();
                            self.shared_cache.store_v3_module(&mod_key, &vm, &warnings);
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
            reason: if self.mode == CacheMode::Full {
                "forced_full"
            } else {
                "new_key"
            },
        }
    }
}

// --- wave ---
// Wave scheduling: compile one wave in the pool, restore canonical order and
// merge its results into the cache, facts and diagnostics of the whole run.

/// Everything a wave reads that the caller owns for the whole compilation.
struct WaveInputs<'a> {
    unit_compiler: &'a dyn SpiUnitCompiler,
    ws: &'a WorkspaceSnapshot,
    snapshot: &'a Snapshot,
    profile: &'a str,
    target: &'a str,
    limits: DiagnosticLimits,
    collect_facts: bool,
    workers: usize,
    shared_cache: &'a Cache,
    mode: CacheMode,
}

/// Runs every wave in order and returns the verified modules. Facts,
/// diagnostics and cache counters are merged into the caller's accumulators.
fn run_waves(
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
            unit_compiler: inputs.unit_compiler,
            ws: inputs.ws,
            snapshot: inputs.snapshot,
            profile: inputs.profile,
            target: inputs.target,
            limits: inputs.limits,
            collect_facts: inputs.collect_facts,
            shared_cache: inputs.shared_cache,
            mode: inputs.mode,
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
    let mut reason = out.reason;
    if out.hit {
        cache.reuse.modules.hits += 1;
    } else if !out.diagnostics.has_errors() {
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

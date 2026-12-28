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
use utiny_frontends::spi::FrontendSsaUnitOutput;
use utiny_frontends::spi::FrontendUnitOutput;
use utiny_frontends::spi::LanguageFrontend;
use utiny_frontends::spi::SsaUnitCompileContext;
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
        build_unit_schedule(frontend, ws, dep_graph.module_deps, &mut total_bag)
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
    pub(crate) unsigned_char: bool,
    pub(crate) short_wchar: bool,
    pub(crate) undefs: Vec<String>,
    pub(crate) codegen_flags: Vec<String>,
    pub(crate) opt_level: u8,
    pub(crate) debug: bool,
    pub(crate) pic: bool,
    pub(crate) lto: bool,
    pub(crate) bridge_build_kind: utiny_frontends::spi::BridgeBuildKind,
    pub(crate) link_dirs: Vec<String>,
    pub(crate) link_libs: Vec<String>,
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
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
            opt_level: 0,
            debug: false,
            pic: false,
            lto: false,
            bridge_build_kind: utiny_frontends::spi::BridgeBuildKind::CheckOnly,
            link_dirs: Vec::new(),
            link_libs: Vec::new(),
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

pub(crate) fn ssa_build_config_for_input(
    input: &crate::workspace::ProjectInput,
    explicit_triple: Option<&str>,
) -> SsaBuildConfig {
    let target_triple = explicit_triple
        .map(str::to_owned)
        .or_else(|| {
            input
                .workspace
                .as_ref()
                .and_then(|w| w.target_triple.clone())
        })
        .unwrap_or_else(|| host_default_triple().to_owned());
    SsaBuildConfig {
        target_triple,
        ..SsaBuildConfig::default()
    }
}

pub(crate) struct SsaModularCompileOutcome {
    pub(crate) modules: Vec<SsaModule<Verified>>,
    pub(crate) diagnostics: DiagnosticBag,
}

pub(crate) struct MixedModularCompileOutcome {
    pub(crate) v2_modules: Vec<VerifiedModuleIrV2>,
    pub(crate) ssa_modules: Vec<SsaModule<Verified>>,
    pub(crate) bridge_outputs: Vec<utiny_frontends::spi::BridgeCompileOutput>,
    #[allow(dead_code)]
    pub(crate) facts: AnalysisFacts,
    pub(crate) diagnostics: DiagnosticBag,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct PreparedSsaUnit {
    module_id: String,
    source_digest: String,
    closure_digest: [u8; 32],
    cache_key_material: Vec<u8>,
    dep_interfaces: BTreeMap<String, String>,
    unit_inlined_files: Vec<String>,
    unit_inlined_deps: Vec<(String, String)>,
}

fn unit_inlined_subset(
    mod_snap: &ModuleSnapshot,
    inlined_sources: &BTreeSet<String>,
) -> Vec<String> {
    let mut out: Vec<String> = mod_snap
        .files
        .iter()
        .filter(|f| inlined_sources.contains(*f))
        .cloned()
        .collect();
    out.sort();
    out
}

fn unit_inlined_deps_subset(
    mod_snap: &ModuleSnapshot,
    inlined_by_includer: &BTreeMap<String, BTreeSet<String>>,
    ws_file_digests: &BTreeMap<&str, &str>,
) -> Vec<(String, String)> {
    let mut out = BTreeMap::new();
    for f in &mod_snap.files {
        if let Some(deps) = inlined_by_includer.get(f) {
            for dep_path in deps {
                if let Some(&digest) = ws_file_digests.get(dep_path.as_str()) {
                    out.insert(dep_path.clone(), digest.to_owned());
                }
            }
        }
    }
    out.into_iter().collect()
}

struct SsaUnitRunMeta {
    source_digest: String,
    interface_digest: String,
    cache_key: String,
    module: Option<SsaModule<Verified>>,
    diagnostics: DiagnosticBag,
    included_hashes: BTreeMap<String, [u8; 32]>,
    hit: bool,
    reason: &'static str,
}

struct SsaWaveRunCtx {
    ws: Arc<WorkspaceSnapshot>,
    units_by_id: Arc<BTreeMap<String, ModuleSnapshot>>,
    module_deps: Arc<BTreeMap<String, Vec<String>>>,
    dep_interfaces: BTreeMap<String, String>,
    inlined_sources: Arc<BTreeSet<String>>,
    inlined_by_includer: Arc<BTreeMap<String, BTreeSet<String>>>,
    profile: String,
    ssa_cfg: SsaBuildConfig,
    mode: CacheMode,
    limits: DiagnosticLimits,
    frontend: Arc<dyn LanguageFrontend>,
    shared_state: Option<Arc<dyn std::any::Any + Send + Sync>>,
    mem_units: crate::cache::SsaMemUnits,
    disk_dir: Option<std::path::PathBuf>,
    max_bytes: u64,
    run_meta: std::sync::Mutex<BTreeMap<String, SsaUnitRunMeta>>,
}

struct SsaDbHooks {
    active: std::sync::RwLock<Option<Arc<SsaWaveRunCtx>>>,
}

impl SsaDbHooks {
    fn new() -> Self {
        Self {
            active: std::sync::RwLock::new(None),
        }
    }

    fn set_ctx(&self, ctx: Option<Arc<SsaWaveRunCtx>>) {
        if let Ok(mut guard) = self.active.write() {
            *guard = ctx;
        }
    }

    fn current_ctx(&self) -> Option<Arc<SsaWaveRunCtx>> {
        self.active.read().ok().and_then(|g| g.clone())
    }
}

fn ssa_diag_output(
    code: &str,
    message: String,
    help: &str,
    interface_digest: [u8; 32],
) -> utiny_db::TrackedOutput<Vec<u8>> {
    utiny_db::TrackedOutput {
        value: None,
        diagnostics: vec![*Diagnostic::project_config(code, message, help)],
        interface_digest,
    }
}

impl utiny_db::CompilerHooks for SsaDbHooks {
    fn parse_unit(
        &self,
        source: &[u8],
        closure_digest: [u8; 32],
    ) -> utiny_db::TrackedOutput<Vec<u8>> {
        self.parse_unit_with_path("", source, closure_digest)
    }

    fn parse_unit_with_path(
        &self,
        logical_path: &str,
        _source: &[u8],
        closure_digest: [u8; 32],
    ) -> utiny_db::TrackedOutput<Vec<u8>> {
        let Some(ctx) = self.current_ctx() else {
            return ssa_diag_output(
                "E-DB-CONTEXT",
                "SsaDbHooks invoked without an active compilation context".to_owned(),
                "attach a wave run context before querying parse_unit",
                closure_digest,
            );
        };
        let Some(ssa_compiler) = ctx.frontend.as_ssa_unit_compiler() else {
            return ssa_diag_output(
                "E-SPI-MODE",
                format!(
                    "frontend `{}` does not implement SsaUnitCompiler",
                    ctx.profile
                ),
                "implement SsaUnitCompiler on the frontend",
                closure_digest,
            );
        };
        let Some(mod_snap) = ctx.units_by_id.get(logical_path) else {
            return ssa_diag_output(
                "E-PROJECT-MISSING-FILE",
                format!("compilation unit not found in schedule: {logical_path}"),
                "ensure the unit exists in the workspace schedule",
                closure_digest,
            );
        };
        let mut my_dep_ifaces = BTreeMap::new();
        if let Some(deps) = ctx.module_deps.get(logical_path) {
            for dep_id in deps {
                if let Some(iface) = ctx.dep_interfaces.get(dep_id) {
                    my_dep_ifaces.insert(dep_id.clone(), iface.clone());
                }
            }
        }
        let key_input = match ssa_compiler.prepare_ssa_unit_key(
            &ctx.ws,
            mod_snap,
            &ctx.ssa_cfg.target_triple,
            ctx.ssa_cfg.sysroot.as_deref(),
            &my_dep_ifaces,
        ) {
            Ok(k) => k,
            Err(bag) => {
                return utiny_db::TrackedOutput {
                    value: None,
                    diagnostics: bag.items().to_vec(),
                    interface_digest: closure_digest,
                };
            }
        };
        let ws_file_digests: BTreeMap<&str, &str> = ctx
            .ws
            .snapshot
            .files
            .iter()
            .map(|f| (f.logical_path.as_str(), f.digest.as_str()))
            .collect();
        let unit_inlined_files = unit_inlined_subset(mod_snap, &ctx.inlined_sources);
        let unit_inlined_deps =
            unit_inlined_deps_subset(mod_snap, &ctx.inlined_by_includer, &ws_file_digests);
        let prepared = PreparedSsaUnit {
            module_id: logical_path.to_owned(),
            source_digest: key_input.source_digest,
            closure_digest,
            cache_key_material: key_input.cache_key_material,
            dep_interfaces: my_dep_ifaces,
            unit_inlined_files,
            unit_inlined_deps,
        };
        let Ok(bytes) = serde_json::to_vec(&prepared) else {
            return ssa_diag_output(
                "E-DB-SERIALIZE",
                format!("failed to serialize prepared unit `{logical_path}`"),
                "inspect unit key metadata",
                closure_digest,
            );
        };
        let iface = utiny_base::hash::blake3_digest(&bytes);
        utiny_db::TrackedOutput {
            value: Some(bytes),
            diagnostics: Vec::new(),
            interface_digest: iface,
        }
    }

    fn compile_unit_ir(
        &self,
        parsed: &[u8],
        interface_digest: [u8; 32],
        flags_digest: [u8; 32],
    ) -> utiny_db::TrackedOutput<Vec<u8>> {
        let Some(ctx) = self.current_ctx() else {
            return ssa_diag_output(
                "E-DB-CONTEXT",
                "SsaDbHooks invoked without an active compilation context".to_owned(),
                "attach a wave run context before querying compile_unit_ir",
                interface_digest,
            );
        };
        let Ok(prepared) = serde_json::from_slice::<PreparedSsaUnit>(parsed) else {
            return ssa_diag_output(
                "E-DB-DESERIALIZE",
                "failed to deserialize PreparedSsaUnit".to_owned(),
                "re-run parse_unit to regenerate valid metadata",
                interface_digest,
            );
        };
        let inlined_bytes =
            serde_json::to_vec(&(&prepared.unit_inlined_files, &prepared.unit_inlined_deps))
                .unwrap_or_default();
        let salsa_key = format!(
            "{}:{}:{}",
            utiny_base::hash::blake3_hex(&prepared.closure_digest),
            utiny_base::hash::blake3_hex(&flags_digest),
            utiny_base::hash::blake3_hex(&inlined_bytes),
        );
        let cache_key = Cache::ssa_v3_unit_key(
            &ctx.profile,
            &ctx.ssa_cfg.target_triple,
            &prepared.module_id,
            &salsa_key,
            &prepared.cache_key_material,
        );
        if ctx.mode == CacheMode::Default {
            let disk = ctx.disk_dir.as_deref().map(|d| (d, ctx.max_bytes));
            if let Some((vmod, iface_str, cached_warnings, reason)) =
                Cache::load_ssa_v3_unit_from(&ctx.mem_units, disk, &cache_key)
            {
                let mut cached_bag = DiagnosticBag::new(ctx.limits);
                for w in &cached_warnings {
                    cached_bag.push(w.clone());
                }
                let included_hashes = ctx
                    .mem_units
                    .lock()
                    .ok()
                    .and_then(|m| m.get(&cache_key).map(|e| e.included_file_hashes.clone()))
                    .unwrap_or_default();
                let ir_bytes = serde_json::to_vec(vmod.data()).ok();
                let iface_bytes = utiny_base::hash::blake3_digest(iface_str.as_bytes());
                if let Ok(mut meta_map) = ctx.run_meta.lock() {
                    meta_map.insert(
                        prepared.module_id.clone(),
                        SsaUnitRunMeta {
                            source_digest: prepared.source_digest,
                            interface_digest: iface_str,
                            cache_key,
                            module: Some(vmod),
                            diagnostics: cached_bag,
                            included_hashes,
                            hit: true,
                            reason,
                        },
                    );
                }
                return utiny_db::TrackedOutput {
                    value: ir_bytes,
                    diagnostics: cached_warnings,
                    interface_digest: iface_bytes,
                };
            }
        }
        let Some(ssa_compiler) = ctx.frontend.as_ssa_unit_compiler() else {
            return ssa_diag_output(
                "E-SPI-MODE",
                format!(
                    "frontend `{}` does not implement SsaUnitCompiler",
                    ctx.profile
                ),
                "implement SsaUnitCompiler on the frontend",
                interface_digest,
            );
        };
        let Some(mod_snap) = ctx.units_by_id.get(&prepared.module_id) else {
            return ssa_diag_output(
                "E-PROJECT-MISSING-FILE",
                format!("compilation unit not found: {}", prepared.module_id),
                "ensure the unit exists in the workspace schedule",
                interface_digest,
            );
        };
        let compile_ctx = SsaUnitCompileContext {
            workspace: &ctx.ws,
            module: mod_snap,
            target_triple: &ctx.ssa_cfg.target_triple,
            sysroot: ctx.ssa_cfg.sysroot.as_deref(),
            freestanding: ctx.ssa_cfg.freestanding,
            opt_level: ctx.ssa_cfg.opt_level,
            snapshot_id: &ctx.ws.snapshot.id,
            dep_interfaces: &prepared.dep_interfaces,
            shared_state: ctx.shared_state.as_deref(),
            limits: ctx.limits,
        };
        let out: FrontendSsaUnitOutput = ssa_compiler.compile_ssa_unit(&compile_ctx);
        let included_hashes = Cache::hash_included_files(&out.included_files);
        if ctx.mode == CacheMode::Default && !out.diagnostics.has_errors() {
            if let Some(ref vmod) = out.module {
                let warnings: Vec<_> = out
                    .diagnostics
                    .items()
                    .iter()
                    .filter(|d| d.is_warning())
                    .cloned()
                    .collect();
                let disk = ctx.disk_dir.as_deref().map(|d| (d, ctx.max_bytes));
                Cache::store_ssa_v3_unit_to(
                    &ctx.mem_units,
                    disk,
                    &cache_key,
                    vmod,
                    &out.interface_digest,
                    &included_hashes,
                    &warnings,
                );
            }
        }
        let ir_bytes = out
            .module
            .as_ref()
            .and_then(|m| serde_json::to_vec(m.data()).ok());
        let all_diags = out.diagnostics.items().to_vec();
        let iface_bytes = utiny_base::hash::blake3_digest(out.interface_digest.as_bytes());
        let source_digest = if out.source_digest.is_empty() {
            prepared.source_digest
        } else {
            out.source_digest
        };
        let iface_str = out.interface_digest;
        if let Ok(mut meta_map) = ctx.run_meta.lock() {
            meta_map.insert(
                prepared.module_id,
                SsaUnitRunMeta {
                    source_digest,
                    interface_digest: iface_str,
                    cache_key,
                    module: out.module,
                    diagnostics: out.diagnostics,
                    included_hashes,
                    hit: false,
                    reason: if ctx.mode == CacheMode::Full {
                        "forced_full"
                    } else {
                        "new_key"
                    },
                },
            );
        }
        utiny_db::TrackedOutput {
            value: ir_bytes,
            diagnostics: all_diags,
            interface_digest: iface_bytes,
        }
    }

    fn emit_object(
        &self,
        ir: &[u8],
        interface_digest: [u8; 32],
        target_triple: &str,
    ) -> utiny_db::TrackedOutput<Vec<u8>> {
        use utiny_backend_llvm::{
            CompileObjectOpts, EmitOpts, HostToolchain, LlvmSsaEmitter, NativeEmitter,
            ProcessToolchainPort, ToolchainConfig,
        };
        let data: utiny_ir::ssa::SsaModuleData = match serde_json::from_slice(ir) {
            Ok(d) => d,
            Err(err) => {
                return ssa_diag_output(
                    "E-SSA-DESERIALIZE",
                    format!("failed to deserialize SSA IR bytes for object emission: {err}"),
                    "ensure compile_unit_ir produced valid SsaModuleData JSON",
                    interface_digest,
                );
            }
        };
        // R4: verify SSA IR before emitting any native object bytes.
        let verified = match utiny_ir::ssa::verify_ssa(SsaModule::from_data(data)) {
            Ok(v) => v,
            Err(bag) => {
                return utiny_db::TrackedOutput {
                    value: None,
                    diagnostics: bag.items().to_vec(),
                    interface_digest,
                };
            }
        };
        let active = self.current_ctx();
        let (opt_level, debug, sanitizers, sysroot, codegen_flags) = match active.as_deref() {
            Some(ctx) => (
                ctx.ssa_cfg.opt_level,
                ctx.ssa_cfg.debug,
                ctx.ssa_cfg.sanitizers.clone(),
                ctx.ssa_cfg.sysroot.as_deref().map(std::path::PathBuf::from),
                ctx.ssa_cfg.codegen_flags.clone(),
            ),
            None => (0, false, Vec::new(), None, Vec::new()),
        };
        let emit_opts = EmitOpts {
            debug,
            opt_level,
            target_triple: Some(target_triple.to_owned()),
            sanitizers: sanitizers.clone(),
            codegen_flags: codegen_flags.clone(),
            ..EmitOpts::default()
        };
        let emitted = match LlvmSsaEmitter.emit(&verified, &emit_opts) {
            Ok(u) => u,
            Err(bag) => {
                return utiny_db::TrackedOutput {
                    value: None,
                    diagnostics: bag.items().to_vec(),
                    interface_digest,
                };
            }
        };
        let toolchain = match HostToolchain::discover(
            ToolchainConfig {
                target_triple: Some(target_triple.to_owned()),
                sysroot,
                ..ToolchainConfig::default()
            },
            Arc::new(ProcessToolchainPort),
        ) {
            Ok(tc) => tc,
            Err(diag) => {
                return utiny_db::TrackedOutput {
                    value: None,
                    diagnostics: vec![*diag],
                    interface_digest,
                };
            }
        };
        let obj_opts = CompileObjectOpts {
            opt_level,
            debug,
            sanitizers,
            codegen_flags,
            ..CompileObjectOpts::default()
        };
        match toolchain.compile_ir_to_object(&emitted.llvm_ir, &obj_opts) {
            Ok(obj_bytes) => utiny_db::TrackedOutput {
                value: Some(obj_bytes),
                diagnostics: emitted.warnings,
                interface_digest,
            },
            Err(diag) => {
                let mut diags = emitted.warnings;
                diags.push(*diag);
                utiny_db::TrackedOutput {
                    value: None,
                    diagnostics: diags,
                    interface_digest,
                }
            }
        }
    }
}

struct LastSsaUnitRecord {
    cache_key: String,
    source_digest: String,
    interface_digest: String,
    included_hashes: BTreeMap<String, [u8; 32]>,
}

pub(crate) struct SalsaSessionState {
    session_fp: String,
    db: utiny_db::CompilationDb,
    hooks: Arc<SsaDbHooks>,
    headers_by_path: BTreeMap<String, utiny_db::HeaderInput>,
    sources_by_id: BTreeMap<String, utiny_db::SourceInput>,
    flags_input: utiny_db::FlagsInput,
    ws_input: utiny_db::WorkspaceInput,
    last_units: BTreeMap<String, LastSsaUnitRecord>,
}

fn ssa_effective_toolchain_fp(ws: &WorkspaceSnapshot, ssa_cfg: &SsaBuildConfig) -> String {
    let raw = serde_json::to_vec(&(
        "utiny.ssa.flags.v3",
        &ssa_cfg.toolchain_fp,
        &ssa_cfg.sysroot,
        ssa_cfg.freestanding || ws.freestanding,
        ssa_cfg.unsigned_char || ws.unsigned_char,
        ssa_cfg.short_wchar || ws.short_wchar,
        &ssa_cfg.undefs,
        &ws.undefs,
        &ssa_cfg.codegen_flags,
        &ws.codegen_flags,
        ws.stdlib,
        &ws.language_standard,
    ))
    .expect("ssa flags fp serializable");
    utiny_base::hash::blake3_hex(&raw)
}

fn ssa_session_fp(profile: &str, ws: &WorkspaceSnapshot, ssa_cfg: &SsaBuildConfig) -> String {
    let raw = serde_json::to_vec(&(
        profile,
        &ssa_cfg.target_triple,
        ws.stdlib,
        ssa_cfg.freestanding || ws.freestanding,
        ssa_cfg.unsigned_char || ws.unsigned_char,
        ssa_cfg.short_wchar || ws.short_wchar,
        &ssa_cfg.undefs,
        &ws.undefs,
        &ssa_cfg.codegen_flags,
        &ws.codegen_flags,
        &ws.language_standard,
        &ssa_cfg.sysroot,
    ))
    .expect("ssa session fp serializable");
    utiny_base::hash::blake3_hex(&raw)
}

fn pack_ssa_unit_bytes(
    ws: &WorkspaceSnapshot,
    mod_snap: &ModuleSnapshot,
    dep_interfaces: &BTreeMap<String, String>,
    unit_inlined_files: &[String],
    unit_inlined_deps: &[(String, String)],
) -> Vec<u8> {
    let mut buf = Vec::new();
    let push = |b: &mut Vec<u8>, bytes: &[u8]| {
        b.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
        b.extend_from_slice(bytes);
    };
    push(&mut buf, mod_snap.module_id.as_bytes());
    push(&mut buf, mod_snap.language_profile.as_bytes());
    for fpath in &mod_snap.files {
        push(&mut buf, b"f");
        push(&mut buf, fpath.as_bytes());
        if let Some(cf) = ws.snapshot.files.iter().find(|f| f.logical_path == *fpath) {
            push(&mut buf, &cf.bytes);
        }
    }
    for (k, v) in &mod_snap.defines {
        push(&mut buf, b"D");
        push(&mut buf, k.as_bytes());
        push(&mut buf, v.as_bytes());
    }
    for inc in &mod_snap.include_dirs {
        push(&mut buf, b"I");
        push(&mut buf, inc.as_bytes());
    }
    for (dep_id, iface) in dep_interfaces {
        push(&mut buf, b"dep");
        push(&mut buf, dep_id.as_bytes());
        push(&mut buf, iface.as_bytes());
    }
    for inlined in unit_inlined_files {
        push(&mut buf, b"inl");
        push(&mut buf, inlined.as_bytes());
    }
    for (dep_path, dep_digest) in unit_inlined_deps {
        push(&mut buf, b"ind");
        push(&mut buf, dep_path.as_bytes());
        push(&mut buf, dep_digest.as_bytes());
    }
    buf
}

fn init_salsa_state(
    session_fp: String,
    profile: &str,
    ws: &WorkspaceSnapshot,
    ssa_cfg: &SsaBuildConfig,
    eff_toolchain_fp: String,
) -> SalsaSessionState {
    use utiny_db::{CompilationDb, FlagsInput, HeaderInput, WorkspaceInput};
    let hooks = Arc::new(SsaDbHooks::new());
    let db = CompilationDb::new(hooks.clone());
    let mut headers_by_path = BTreeMap::new();
    let mut header_inputs = Vec::with_capacity(ws.headers.len());
    let mut sorted_headers: Vec<_> = ws.headers.iter().collect();
    sorted_headers.sort_by(|a, b| a.logical_path.cmp(&b.logical_path));
    for h in sorted_headers {
        let inp = HeaderInput::new(&db, h.logical_path.clone(), h.bytes.clone());
        headers_by_path.insert(h.logical_path.clone(), inp);
        header_inputs.push(inp);
    }
    let mut sorted_defines: Vec<(String, Option<String>)> = ws
        .defines
        .iter()
        .map(|(k, v)| (k.clone(), Some(v.clone())))
        .collect();
    sorted_defines.sort();
    let flags_input = FlagsInput::new(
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
        eff_toolchain_fp,
    );
    let ws_input = WorkspaceInput::new(&db, Vec::new(), header_inputs, flags_input);
    SalsaSessionState {
        session_fp,
        db,
        hooks,
        headers_by_path,
        sources_by_id: BTreeMap::new(),
        flags_input,
        ws_input,
        last_units: BTreeMap::new(),
    }
}

fn sync_salsa_workspace_inputs(
    state: &mut SalsaSessionState,
    profile: &str,
    ws: &WorkspaceSnapshot,
    ssa_cfg: &SsaBuildConfig,
    eff_toolchain_fp: &str,
) {
    use utiny_db::{HeaderInput, Setter};
    let mut sorted_headers: Vec<_> = ws.headers.iter().collect();
    sorted_headers.sort_by(|a, b| a.logical_path.cmp(&b.logical_path));
    let keys_match = sorted_headers.len() == state.headers_by_path.len()
        && sorted_headers
            .iter()
            .zip(state.headers_by_path.keys())
            .all(|(h, k)| h.logical_path == *k);
    if keys_match {
        for h in sorted_headers {
            let inp = state.headers_by_path[&h.logical_path];
            if inp.bytes(&state.db) != &h.bytes {
                inp.set_bytes(&mut state.db).to(h.bytes.clone());
            }
        }
    } else {
        let mut next_map = BTreeMap::new();
        let mut next_vec = Vec::with_capacity(sorted_headers.len());
        for h in sorted_headers {
            let inp = if let Some(&existing) = state.headers_by_path.get(&h.logical_path) {
                if existing.bytes(&state.db) != &h.bytes {
                    existing.set_bytes(&mut state.db).to(h.bytes.clone());
                }
                existing
            } else {
                HeaderInput::new(&state.db, h.logical_path.clone(), h.bytes.clone())
            };
            next_map.insert(h.logical_path.clone(), inp);
            next_vec.push(inp);
        }
        state.headers_by_path = next_map;
        state.ws_input.set_headers(&mut state.db).to(next_vec);
    }

    let flags = state.flags_input;
    if flags.profile(&state.db) != profile {
        flags.set_profile(&mut state.db).to(profile.to_owned());
    }
    if flags.target_triple(&state.db) != &ssa_cfg.target_triple {
        flags
            .set_target_triple(&mut state.db)
            .to(ssa_cfg.target_triple.clone());
    }
    let mut sorted_defines: Vec<(String, Option<String>)> = ws
        .defines
        .iter()
        .map(|(k, v)| (k.clone(), Some(v.clone())))
        .collect();
    sorted_defines.sort();
    if flags.defines(&state.db) != &sorted_defines {
        flags.set_defines(&mut state.db).to(sorted_defines);
    }
    if flags.include_dirs(&state.db) != &ws.include_dirs {
        flags
            .set_include_dirs(&mut state.db)
            .to(ws.include_dirs.clone());
    }
    if flags.forced_includes(&state.db) != &ws.forced_includes {
        flags
            .set_forced_includes(&mut state.db)
            .to(ws.forced_includes.clone());
    }
    if flags.opt_level(&state.db) != ssa_cfg.opt_level {
        flags.set_opt_level(&mut state.db).to(ssa_cfg.opt_level);
    }
    if flags.debug(&state.db) != ssa_cfg.debug {
        flags.set_debug(&mut state.db).to(ssa_cfg.debug);
    }
    if flags.safety_checks(&state.db) != ssa_cfg.safety_checks {
        flags
            .set_safety_checks(&mut state.db)
            .to(ssa_cfg.safety_checks);
    }
    if flags.sanitizers(&state.db) != &ssa_cfg.sanitizers {
        flags
            .set_sanitizers(&mut state.db)
            .to(ssa_cfg.sanitizers.clone());
    }
    if flags.toolchain_fp(&state.db) != eff_toolchain_fp {
        flags
            .set_toolchain_fp(&mut state.db)
            .to(eff_toolchain_fp.to_owned());
    }
}

/// Wave-parallel compiler for any `LanguageFrontend` implementing
/// `CompilationMode::ModularSsaV3` + `SsaUnitCompiler`, backed by real `utiny-db`
/// Salsa tracked queries (`SsaDbHooks`) and atomic `.utenv` disk caching.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_modular_ssa_v3_parallel(
    frontend: Arc<dyn LanguageFrontend>,
    ws: &WorkspaceSnapshot,
    _snapshot: &Snapshot,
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
    let module_deps = match frontend.extract_module_dependencies(ws) {
        Ok(deps) => deps,
        Err(bag) => {
            total_bag.merge(bag);
            return SsaModularCompileOutcome {
                modules: Vec::new(),
                diagnostics: total_bag,
            };
        }
    };

    let Some((units_by_id, waves, module_deps)) =
        build_unit_schedule(frontend.as_ref(), ws, module_deps, &mut total_bag)
    else {
        return SsaModularCompileOutcome {
            modules: Vec::new(),
            diagnostics: total_bag,
        };
    };

    let eff_toolchain_fp = ssa_effective_toolchain_fp(ws, ssa_cfg);
    let session_fp = ssa_session_fp(profile, ws, ssa_cfg);

    let mut state = match mode {
        CacheMode::Full => {
            init_salsa_state(session_fp, profile, ws, ssa_cfg, eff_toolchain_fp.clone())
        }
        CacheMode::Default => {
            let taken = shared_cache
                .salsa_slot
                .lock()
                .ok()
                .and_then(|mut g| g.take());
            match taken {
                Some(existing)
                    if existing.session_fp == session_fp
                        && existing
                            .last_units
                            .values()
                            .all(|u| crate::cache::included_files_fresh(&u.included_hashes)) =>
                {
                    existing
                }
                _ => init_salsa_state(session_fp, profile, ws, ssa_cfg, eff_toolchain_fp.clone()),
            }
        }
    };

    sync_salsa_workspace_inputs(&mut state, profile, ws, ssa_cfg, &eff_toolchain_fp);

    let mem_units = if mode == CacheMode::Default {
        shared_cache.ssa_mem_units()
    } else {
        Arc::new(std::sync::Mutex::new(BTreeMap::new()))
    };
    let disk_dir = if mode == CacheMode::Default {
        shared_cache.directory.clone()
    } else {
        None
    };
    let ws_arc = Arc::new(ws.clone());
    let units_arc = Arc::new(units_by_id);
    let deps_arc = Arc::new(module_deps);
    let shared_state = frontend.create_shared_state();
    let ws_file_digests: BTreeMap<&str, &str> = ws
        .snapshot
        .files
        .iter()
        .map(|f| (f.logical_path.as_str(), f.digest.as_str()))
        .collect();
    let mut inlined_by_includer: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut inlined_targets: BTreeSet<String> = BTreeSet::new();
    if let Some(ssa_compiler) = frontend.as_ssa_unit_compiler() {
        let mut misses: Vec<(String, ModuleSnapshot)> = Vec::new();
        for mod_snap in units_arc.values() {
            let key = Cache::inlined_deps_key(
                profile,
                &ssa_cfg.target_triple,
                ssa_cfg.sysroot.as_deref(),
                ssa_cfg.freestanding,
                ws,
                mod_snap,
            );
            if mode == CacheMode::Default {
                if let Some(deps) = shared_cache.load_inlined_deps(&key, &ws_file_digests) {
                    for (inc, targets) in deps {
                        inlined_targets.extend(targets.iter().cloned());
                        inlined_by_includer.entry(inc).or_default().extend(targets);
                    }
                    continue;
                }
            }
            misses.push((key, mod_snap.clone()));
        }
        if !misses.is_empty() {
            let target_triple = ssa_cfg.target_triple.clone();
            let sysroot = ssa_cfg.sysroot.clone();
            let freestanding = ssa_cfg.freestanding;
            let discovered: Vec<(String, utiny_frontends::spi::UnitInlinedDiscovery)> =
                if workers <= 1 || misses.len() <= 1 {
                    misses
                        .into_iter()
                        .map(|(key, mod_snap)| {
                            let disc = ssa_compiler.discover_unit_inlined_deps(
                                &ws_arc,
                                &mod_snap,
                                &target_triple,
                                sysroot.as_deref(),
                                freestanding,
                                limits,
                                shared_state.as_deref(),
                            );
                            (key, disc)
                        })
                        .collect()
                } else {
                    let frontend_par = Arc::clone(&frontend);
                    let ws_par = Arc::clone(&ws_arc);
                    let shared_par = shared_state.clone();
                    run_in_pool(workers, move || {
                        misses
                            .into_par_iter()
                            .filter_map(|(key, mod_snap)| {
                                let sc = frontend_par.as_ssa_unit_compiler()?;
                                let disc = sc.discover_unit_inlined_deps(
                                    &ws_par,
                                    &mod_snap,
                                    &target_triple,
                                    sysroot.as_deref(),
                                    freestanding,
                                    limits,
                                    shared_par.as_deref(),
                                );
                                Some((key, disc))
                            })
                            .collect()
                    })
                };
            for (key, disc) in discovered {
                if mode == CacheMode::Default {
                    let mut sibling_digests = BTreeMap::new();
                    for sib_path in disc.includer_to_siblings.values().flatten() {
                        if let Some(&digest) = ws_file_digests.get(sib_path.as_str()) {
                            sibling_digests.insert(sib_path.clone(), digest.to_owned());
                        }
                    }
                    let external_file_hashes = Cache::hash_included_files(&disc.included_files);
                    shared_cache.store_inlined_deps(
                        &key,
                        crate::cache::InlinedDepsRecord {
                            deps: disc.includer_to_siblings.clone(),
                            sibling_digests,
                            external_file_hashes,
                        },
                    );
                }
                for (inc, targets) in disc.includer_to_siblings {
                    inlined_targets.extend(targets.iter().cloned());
                    inlined_by_includer.entry(inc).or_default().extend(targets);
                }
            }
        }
        ssa_compiler.seed_inlined_sources(
            ws,
            &ssa_cfg.target_triple,
            ssa_cfg.sysroot.as_deref(),
            ssa_cfg.freestanding,
            &inlined_targets,
            shared_state.as_deref(),
        );
    }
    let inlined_sources = Arc::new(inlined_targets);
    let inlined_by_includer_arc = Arc::new(inlined_by_includer);
    let mut dep_interfaces: BTreeMap<String, String> = BTreeMap::new();
    let mut verified_mods: Vec<SsaModule<Verified>> = Vec::new();
    let mut salsa_stale_recompiled = false;

    struct SsaUnitJob {
        module_id: String,
        src_input: utiny_db::SourceInput,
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

    let mut source_list_changed = false;
    let mut next_sources_by_id = BTreeMap::new();
    for mid in units_arc.keys() {
        let inp = if let Some(&existing) = state.sources_by_id.get(mid) {
            existing
        } else {
            source_list_changed = true;
            utiny_db::SourceInput::new(&state.db, mid.clone(), Vec::new())
        };
        next_sources_by_id.insert(mid.clone(), inp);
    }
    if next_sources_by_id.len() != state.sources_by_id.len() {
        source_list_changed = true;
    }
    state.sources_by_id = next_sources_by_id;
    state
        .last_units
        .retain(|k, _| state.sources_by_id.contains_key(k));
    if source_list_changed {
        use utiny_db::Setter;
        let all_inputs: Vec<_> = state.sources_by_id.values().copied().collect();
        state.ws_input.set_sources(&mut state.db).to(all_inputs);
    }

    for wave in waves {
        let mut wave_ids = wave;
        wave_ids.sort();
        let mut jobs_vec = Vec::with_capacity(wave_ids.len());
        for mid in wave_ids {
            let mut my_dep_ifaces = BTreeMap::new();
            if let Some(deps) = deps_arc.get(&mid) {
                for dep_id in deps {
                    if let Some(iface) = dep_interfaces.get(dep_id) {
                        my_dep_ifaces.insert(dep_id.clone(), iface.clone());
                    }
                }
            }
            let src_input = state.sources_by_id[&mid];
            if let Some(mod_snap) = units_arc.get(&mid) {
                let unit_inlined_files = unit_inlined_subset(mod_snap, &inlined_sources);
                let unit_inlined_deps =
                    unit_inlined_deps_subset(mod_snap, &inlined_by_includer_arc, &ws_file_digests);
                let packed = pack_ssa_unit_bytes(
                    ws,
                    mod_snap,
                    &my_dep_ifaces,
                    &unit_inlined_files,
                    &unit_inlined_deps,
                );
                if src_input.bytes(&state.db) != &packed {
                    use utiny_db::Setter;
                    src_input.set_bytes(&mut state.db).to(packed);
                }
            }
            jobs_vec.push(SsaUnitJob {
                module_id: mid,
                src_input,
            });
        }

        let wave_ctx = Arc::new(SsaWaveRunCtx {
            ws: Arc::clone(&ws_arc),
            units_by_id: Arc::clone(&units_arc),
            module_deps: Arc::clone(&deps_arc),
            dep_interfaces: dep_interfaces.clone(),
            inlined_sources: Arc::clone(&inlined_sources),
            inlined_by_includer: Arc::clone(&inlined_by_includer_arc),
            profile: profile.to_owned(),
            ssa_cfg: ssa_cfg.clone(),
            mode,
            limits,
            frontend: Arc::clone(&frontend),
            shared_state: shared_state.clone(),
            mem_units: Arc::clone(&mem_units),
            disk_dir: disk_dir.clone(),
            max_bytes: shared_cache.max_bytes,
            run_meta: std::sync::Mutex::new(BTreeMap::new()),
        });
        state.hooks.set_ctx(Some(Arc::clone(&wave_ctx)));

        let ws_input = state.ws_input;
        let query_results: Vec<(String, utiny_db::TrackedOutput<Vec<u8>>)> =
            if workers <= 1 || jobs_vec.len() <= 1 {
                let db_ref = &state.db;
                jobs_vec
                    .into_iter()
                    .map(|job| {
                        let out = utiny_db::compile_unit_ir(db_ref, job.src_input, ws_input);
                        (job.module_id, out)
                    })
                    .collect()
            } else {
                let db_clone = state.db.clone();
                run_in_pool(workers, move || {
                    jobs_vec
                        .into_par_iter()
                        .map_with(db_clone, |worker_db, job| {
                            let out = utiny_db::compile_unit_ir(worker_db, job.src_input, ws_input);
                            (job.module_id, out)
                        })
                        .collect()
                })
            };

        let mut meta_map = wave_ctx
            .run_meta
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default();
        let mut results: Vec<SsaUnitOutcome> = Vec::with_capacity(query_results.len());
        for (mid, tracked) in query_results {
            if let Some(meta) = meta_map.remove(&mid) {
                state.last_units.insert(
                    mid.clone(),
                    LastSsaUnitRecord {
                        cache_key: meta.cache_key,
                        source_digest: meta.source_digest.clone(),
                        interface_digest: meta.interface_digest.clone(),
                        included_hashes: meta.included_hashes,
                    },
                );
                results.push(SsaUnitOutcome {
                    module_id: mid,
                    source_digest: meta.source_digest,
                    interface_digest: meta.interface_digest,
                    module: meta.module,
                    diagnostics: meta.diagnostics,
                    hit: meta.hit,
                    reason: meta.reason,
                });
            } else {
                // True Salsa green hit: verify external included files are still fresh (TOCTOU guard)
                // before reusing mem_units or falling back to tracked.value.
                let last_fresh = state
                    .last_units
                    .get(&mid)
                    .is_none_or(|rec| crate::cache::included_files_fresh(&rec.included_hashes));
                if !last_fresh {
                    salsa_stale_recompiled = true;
                    if let (Some(ssa_compiler), Some(mod_snap)) =
                        (frontend.as_ssa_unit_compiler(), units_arc.get(&mid))
                    {
                        let mut my_dep_ifaces = BTreeMap::new();
                        if let Some(deps) = deps_arc.get(&mid) {
                            for dep_id in deps {
                                if let Some(iface) = dep_interfaces.get(dep_id) {
                                    my_dep_ifaces.insert(dep_id.clone(), iface.clone());
                                }
                            }
                        }
                        let compile_ctx = SsaUnitCompileContext {
                            workspace: &ws_arc,
                            module: mod_snap,
                            target_triple: &ssa_cfg.target_triple,
                            sysroot: ssa_cfg.sysroot.as_deref(),
                            freestanding: ssa_cfg.freestanding,
                            opt_level: ssa_cfg.opt_level,
                            snapshot_id: &ws_arc.snapshot.id,
                            dep_interfaces: &my_dep_ifaces,
                            shared_state: shared_state.as_deref(),
                            limits,
                        };
                        let out = ssa_compiler.compile_ssa_unit(&compile_ctx);
                        let included_hashes = Cache::hash_included_files(&out.included_files);
                        let prev_key = state
                            .last_units
                            .get(&mid)
                            .map(|r| r.cache_key.clone())
                            .unwrap_or_default();
                        if mode == CacheMode::Default
                            && !prev_key.is_empty()
                            && !out.diagnostics.has_errors()
                        {
                            if let Some(ref vmod) = out.module {
                                let warnings: Vec<_> = out
                                    .diagnostics
                                    .items()
                                    .iter()
                                    .filter(|d| d.is_warning())
                                    .cloned()
                                    .collect();
                                let disk = disk_dir.as_deref().map(|d| (d, shared_cache.max_bytes));
                                Cache::store_ssa_v3_unit_to(
                                    &mem_units,
                                    disk,
                                    &prev_key,
                                    vmod,
                                    &out.interface_digest,
                                    &included_hashes,
                                    &warnings,
                                );
                            }
                        }
                        state.last_units.insert(
                            mid.clone(),
                            LastSsaUnitRecord {
                                cache_key: prev_key,
                                source_digest: out.source_digest.clone(),
                                interface_digest: out.interface_digest.clone(),
                                included_hashes,
                            },
                        );
                        results.push(SsaUnitOutcome {
                            module_id: mid,
                            source_digest: out.source_digest,
                            interface_digest: out.interface_digest,
                            module: out.module,
                            diagnostics: out.diagnostics,
                            hit: false,
                            reason: "new_key",
                        });
                        continue;
                    }
                }
                let last = state.last_units.get(&mid);
                let mut module = last
                    .and_then(|rec| {
                        mem_units.lock().ok().and_then(|m| {
                            let entry = m.get(&rec.cache_key)?;
                            crate::cache::included_files_fresh(&entry.included_file_hashes)
                                .then(|| entry.module.clone())
                        })
                    })
                    .or_else(|| {
                        let bytes = tracked.value.as_deref()?;
                        let data: utiny_ir::ssa::SsaModuleData =
                            serde_json::from_slice(bytes).ok()?;
                        utiny_ir::ssa::verify_ssa(SsaModule::from_data(data)).ok()
                    });
                let mut diag_bag = DiagnosticBag::new(limits);
                for d in tracked.diagnostics {
                    diag_bag.push(d);
                }
                if diag_bag.has_errors() {
                    module = None;
                }
                let hit = module.is_some();
                results.push(SsaUnitOutcome {
                    module_id: mid,
                    source_digest: last.map(|r| r.source_digest.clone()).unwrap_or_default(),
                    interface_digest: last.map(|r| r.interface_digest.clone()).unwrap_or_default(),
                    module,
                    diagnostics: diag_bag,
                    hit,
                    reason: if hit { "session_hit" } else { "new_key" },
                });
            }
        }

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

    state.hooks.set_ctx(None);
    if mode == CacheMode::Default && !total_bag.has_errors() && !salsa_stale_recompiled {
        if let Ok(mut slot) = shared_cache.salsa_slot.lock() {
            *slot = Some(state);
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
pub(crate) fn compile_native_bridge_group(
    frontend: &dyn LanguageFrontend,
    ws: &WorkspaceSnapshot,
    profile: &str,
    ssa_cfg: &SsaBuildConfig,
    is_mixed: bool,
    limits: DiagnosticLimits,
) -> (
    Vec<SsaModule<Verified>>,
    Vec<utiny_frontends::spi::BridgeCompileOutput>,
    DiagnosticBag,
) {
    let mut bag = DiagnosticBag::new(limits);
    let Some(bridge) = frontend.as_upstream_bridge() else {
        bag.push_boxed(Diagnostic::project_config(
            "E-SPI-MODE",
            format!(
                "frontend `{profile}` declares NativeBridge but does not implement UpstreamBridge"
            ),
            "implement `UpstreamBridge` and return `Some(self)` from `as_upstream_bridge()`",
        ));
        return (Vec::new(), Vec::new(), bag);
    };
    let shared_state = frontend.create_shared_state();
    let mut modules = ws.modules.clone();
    modules.sort_by(|a, b| a.module_id.cmp(&b.module_id));
    let mut dep_interfaces = BTreeMap::new();
    let mut ssa_modules = Vec::new();
    let mut outputs = Vec::new();
    for module in &modules {
        let ctx = utiny_frontends::spi::BridgeCompileContext {
            workspace: ws,
            module,
            target_triple: &ssa_cfg.target_triple,
            sysroot: ssa_cfg.sysroot.as_deref(),
            freestanding: ssa_cfg.freestanding || ws.freestanding,
            opt_level: ssa_cfg.opt_level,
            debug: ssa_cfg.debug,
            pic: ssa_cfg.pic,
            lto: ssa_cfg.lto,
            build_kind: ssa_cfg.bridge_build_kind,
            link_dirs: &ssa_cfg.link_dirs,
            link_libs: &ssa_cfg.link_libs,
            sanitizers: &ssa_cfg.sanitizers,
            snapshot_id: &ws.snapshot.id,
            dep_interfaces: &dep_interfaces,
            shared_state: shared_state.as_deref(),
            is_mixed,
            limits,
        };
        let out = bridge.compile_bridge(&ctx);
        if !out.interface_digest.is_empty() {
            dep_interfaces.insert(module.module_id.clone(), out.interface_digest.clone());
        }
        ssa_modules.extend(out.ssa_modules.clone());
        bag.merge(out.diagnostics.clone());
        outputs.push(out);
    }
    outputs.sort_by(|a, b| a.module_id.cmp(&b.module_id));
    ssa_modules.sort_by(|a, b| a.module_id().cmp(b.module_id()));
    (ssa_modules, outputs, bag)
}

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
    let mut has_v2 = false;
    let mut has_bridge = false;
    for (profile, modules) in &groups {
        match registry.get(profile) {
            None => total_bag.push_boxed(unknown_profile(profile)),
            Some(frontend) => match frontend.compilation_mode() {
                CompilationMode::ModularSsaV3 if frontend.as_ssa_unit_compiler().is_some() => {}
                CompilationMode::NativeBridge => {
                    has_bridge = true;
                    if frontend.as_upstream_bridge().is_none() {
                        total_bag.push_boxed(Diagnostic::project_config(
                            "E-SPI-MODE",
                            format!(
                                "frontend `{profile}` declares NativeBridge but does not implement UpstreamBridge"
                            ),
                            "implement `UpstreamBridge` and return `Some(self)` from `as_upstream_bridge()`",
                        ));
                    }
                }
                CompilationMode::ModularV2 if frontend.as_unit_compiler().is_some() => {
                    has_v2 = true;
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
    if has_v2 && has_bridge {
        for (profile, modules) in &groups {
            if registry
                .get(profile)
                .is_some_and(|fe| fe.compilation_mode() == CompilationMode::NativeBridge)
            {
                total_bag.push_boxed(unsupported_profile(profile, modules));
            }
        }
    }

    let mut facts = AnalysisFacts::default();
    let mut v2_modules: Vec<VerifiedModuleIrV2> = Vec::new();
    let mut ssa_modules: Vec<SsaModule<Verified>> = Vec::new();
    let mut bridge_outputs: Vec<utiny_frontends::spi::BridgeCompileOutput> = Vec::new();
    if !total_bag.has_errors() {
        for (profile, group_modules) in &groups {
            let Some(frontend) = registry.get(profile) else {
                continue;
            };
            let group_ws = group_workspace(ws, group_modules);
            match frontend.compilation_mode() {
                CompilationMode::ModularSsaV3 => {
                    if frontend.as_ssa_unit_compiler().is_none() {
                        continue;
                    }
                    let outcome = compile_modular_ssa_v3_parallel(
                        Arc::clone(frontend),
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
                CompilationMode::NativeBridge => {
                    let (b_ssa, b_out, b_bag) = compile_native_bridge_group(
                        frontend.as_ref(),
                        &group_ws,
                        profile,
                        ssa_cfg,
                        true,
                        limits,
                    );
                    ssa_modules.extend(b_ssa);
                    bridge_outputs.extend(b_out);
                    total_bag.merge(b_bag);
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
    bridge_outputs.sort_by(|a, b| a.module_id.cmp(&b.module_id));
    MixedModularCompileOutcome {
        v2_modules,
        ssa_modules,
        bridge_outputs,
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
        freestanding: ws.freestanding,
        unsigned_char: ws.unsigned_char,
        short_wchar: ws.short_wchar,
        undefs: ws.undefs.clone(),
        codegen_flags: ws.codegen_flags.clone(),
        root_dir: ws.root_dir.clone(),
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
    module_deps: BTreeMap<String, Vec<String>>,
    total_bag: &mut DiagnosticBag,
) -> Option<UnitSchedule> {
    // Build canonical compilation units according to frontend granularity (`PerModule` vs `PerFile`)
    match frontend.unit_granularity() {
        UnitGranularity::PerFile => Some(per_file_schedule(ws)),
        UnitGranularity::PerModule => per_module_schedule(ws, module_deps, total_bag),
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
    module_deps: BTreeMap<String, Vec<String>>,
    total_bag: &mut DiagnosticBag,
) -> Option<UnitSchedule> {
    let mut map = BTreeMap::new();
    let mut mod_nodes = BTreeSet::new();
    for m in &ws.modules {
        mod_nodes.insert(m.module_id.clone());
        map.insert(m.module_id.clone(), m.clone());
    }
    let cycles = find_cycles(&mod_nodes, &module_deps);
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
    let layers = topo_layers_deps_first(&mod_nodes, &module_deps);
    Some((map, layers, module_deps))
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

#[cfg(test)]
mod tests {
    use crate::cache::CacheMode;
    use crate::parallel::{
        SsaBuildConfig, SsaDbHooks, SsaWaveRunCtx, compile_modular_ssa_v3_parallel,
        host_default_triple,
    };
    use crate::session::Session;
    use crate::workspace::ProjectInput;
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs;
    use std::sync::{Arc, Mutex};
    use utiny_base::diagnostic::DiagnosticLimits;
    use utiny_base::workspace_model::{DiscoveryMode, Manifest, ModuleSnapshot, WorkspaceConfig};
    use utiny_db::{CompilationDb, CompilerHooks, FlagsInput, SourceInput, WorkspaceInput};
    use utiny_frontends::registry::FrontendRegistry;
    use utiny_ir::ssa::{BlockId, SsaBlock, SsaFunction, SsaModuleData, Term};

    fn is_valid_native_obj(bytes: &[u8]) -> bool {
        (bytes.len() >= 4 && &bytes[..4] == b"\x7fELF")
            || (bytes.len() >= 4
                && matches!(
                    &bytes[..4],
                    [0xcf, 0xfa, 0xed, 0xfe] | [0xfe, 0xed, 0xfa, 0xcf]
                ))
    }

    #[test]
    fn test_v2_m4_p1_04_ssa_db_hooks_drive_full_pipeline_and_verify_ir() {
        let dir = std::env::temp_dir().join(format!("utiny-ssa-db-hooks-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        fs::write(dir.join("main.c"), "int main(void) { return 7; }\n").expect("write main.c");

        let input = ProjectInput {
            root: dir.clone(),
            manifest: Manifest {
                language_profile: "c11/0.3".to_owned(),
                target: "native".to_owned(),
                files: vec!["main.c".to_owned()],
            },
            workspace: Some(WorkspaceConfig {
                discovery: DiscoveryMode::Explicit,
                module_path: None,
                modules: Vec::new(),
                include_dirs: Vec::new(),
                defines: BTreeMap::new(),
                forced_includes: Vec::new(),
                stdlib: true,
                entry_module: None,
                schema_version: None,
                abi: None,
                target_triple: None,
                std: None,
                freestanding: false,
                unsigned_char: false,
                short_wchar: false,
                undefs: Vec::new(),
                codegen_flags: Vec::new(),
            }),
        };
        let registry = FrontendRegistry::builtin_copy();
        let ws = input
            .capture_workspace_with_registry(&registry)
            .expect("capture ws");
        let frontend = registry.get("c11/0.3").expect("c11 frontend");
        let triple = host_default_triple().to_owned();
        let mod_snap = ModuleSnapshot {
            module_id: "main.c".to_owned(),
            language_profile: "c11/0.3".to_owned(),
            dir: None,
            files: vec!["main.c".to_owned()],
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
        };
        let mut units = BTreeMap::new();
        units.insert("main.c".to_owned(), mod_snap);

        let hooks = Arc::new(SsaDbHooks::new());
        let wave_ctx = Arc::new(SsaWaveRunCtx {
            ws: Arc::new(ws.clone()),
            units_by_id: Arc::new(units),
            module_deps: Arc::new(BTreeMap::new()),
            dep_interfaces: BTreeMap::new(),
            inlined_sources: Arc::new(BTreeSet::new()),
            inlined_by_includer: Arc::new(BTreeMap::new()),
            profile: "c11/0.3".to_owned(),
            ssa_cfg: SsaBuildConfig {
                target_triple: triple.clone(),
                ..SsaBuildConfig::default()
            },
            mode: CacheMode::Full,
            limits: DiagnosticLimits::default(),
            frontend: Arc::clone(frontend),
            shared_state: frontend.create_shared_state(),
            mem_units: Arc::new(Mutex::new(BTreeMap::new())),
            disk_dir: None,
            max_bytes: 1024 * 1024,
            run_meta: Mutex::new(BTreeMap::new()),
        });
        hooks.set_ctx(Some(wave_ctx));

        let hooks_dyn: Arc<dyn CompilerHooks> = Arc::clone(&hooks) as Arc<dyn CompilerHooks>;
        let db = CompilationDb::new(hooks_dyn);
        let src = SourceInput::new(
            &db,
            "main.c".to_owned(),
            b"int main(void) { return 7; }\n".to_vec(),
        );
        let flags = FlagsInput::new(
            &db,
            "c11/0.3".to_owned(),
            triple.clone(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            0,
            false,
            true,
            Vec::new(),
            "test-fp".to_owned(),
        );
        let ws_in = WorkspaceInput::new(&db, vec![src], Vec::new(), flags);

        let parsed = utiny_db::parse_unit(&db, src, ws_in);
        assert!(
            parsed.value.is_some(),
            "parse_unit failed: {:?}",
            parsed.diagnostics
        );

        let ir_out = utiny_db::compile_unit_ir(&db, src, ws_in);
        assert!(
            ir_out.value.is_some(),
            "compile_unit_ir failed: {:?}",
            ir_out.diagnostics
        );

        let obj_out = utiny_db::emit_object(&db, src, ws_in);
        let obj_bytes = obj_out
            .value
            .expect("emit_object must produce object bytes");
        assert!(
            is_valid_native_obj(&obj_bytes),
            "expected valid ELF/Mach-O object header, got {:?}",
            &obj_bytes[..obj_bytes.len().min(8)]
        );

        // Corrupt JSON IR bytes fail cleanly.
        let bad_json = hooks.emit_object(b"{corrupt", [0; 32], &triple);
        assert!(bad_json.value.is_none());
        assert!(!bad_json.diagnostics.is_empty());

        // Structurally invalid SSA IR fails verify_ssa (R4).
        let mut bad_data: SsaModuleData =
            serde_json::from_slice(ir_out.value.as_deref().expect("ir bytes")).expect("json ir");
        let bad_fn: &mut SsaFunction = bad_data.functions.iter_mut().next().expect("main fn").1;
        let bad_blk_id = bad_fn.entry.unwrap_or(BlockId(0));
        let bad_blk: &mut SsaBlock = bad_fn.blocks.get_mut(bad_blk_id.0).expect("entry block");
        bad_blk.term = Term::Br(BlockId(999));
        let bad_bytes = serde_json::to_vec(&bad_data).expect("serialize bad ir");
        let bad_ssa = hooks.emit_object(&bad_bytes, [0; 32], &triple);
        assert!(
            bad_ssa.value.is_none(),
            "corrupt SSA must be rejected by verify_ssa"
        );
        assert!(!bad_ssa.diagnostics.is_empty());

        // Toggling freestanding invalidates Salsa cleanly (no stale green hit).
        let sess = Session::new();
        let mut cache1 = sess.cache_access(&input);
        let cfg_hosted = SsaBuildConfig {
            freestanding: false,
            ..SsaBuildConfig::default()
        };
        let out1 = compile_modular_ssa_v3_parallel(
            Arc::clone(frontend),
            &ws,
            &ws.snapshot,
            "c11/0.3",
            &cfg_hosted,
            &mut cache1,
            1,
            DiagnosticLimits::default(),
        );
        assert!(!out1.diagnostics.has_errors());
        assert_eq!(cache1.reuse.modules.misses, 1);

        let mut cache2 = sess.cache_access(&input);
        let cfg_free = SsaBuildConfig {
            freestanding: true,
            ..SsaBuildConfig::default()
        };
        let out2 = compile_modular_ssa_v3_parallel(
            Arc::clone(frontend),
            &ws,
            &ws.snapshot,
            "c11/0.3",
            &cfg_free,
            &mut cache2,
            1,
            DiagnosticLimits::default(),
        );
        assert!(!out2.diagnostics.has_errors());
        assert_eq!(
            cache2.reuse.modules.hits, 0,
            "freestanding toggle must invalidate Salsa"
        );
        assert_eq!(cache2.reuse.modules.misses, 1);

        // TEST-V2-3A4-06: toggling unsigned_char / short_wchar / codegen_flags invalidates Salsa.
        let mut cache3 = sess.cache_access(&input);
        let cfg_uchar = SsaBuildConfig {
            freestanding: true,
            unsigned_char: true,
            ..SsaBuildConfig::default()
        };
        let out3 = compile_modular_ssa_v3_parallel(
            Arc::clone(frontend),
            &ws,
            &ws.snapshot,
            "c11/0.3",
            &cfg_uchar,
            &mut cache3,
            1,
            DiagnosticLimits::default(),
        );
        assert!(!out3.diagnostics.has_errors());
        assert_eq!(
            cache3.reuse.modules.hits, 0,
            "unsigned_char toggle must invalidate Salsa"
        );

        let mut cache4 = sess.cache_access(&input);
        let cfg_swchar = SsaBuildConfig {
            freestanding: true,
            unsigned_char: true,
            short_wchar: true,
            ..SsaBuildConfig::default()
        };
        let out4 = compile_modular_ssa_v3_parallel(
            Arc::clone(frontend),
            &ws,
            &ws.snapshot,
            "c11/0.3",
            &cfg_swchar,
            &mut cache4,
            1,
            DiagnosticLimits::default(),
        );
        assert!(!out4.diagnostics.has_errors());
        assert_eq!(
            cache4.reuse.modules.hits, 0,
            "short_wchar toggle must invalidate Salsa"
        );

        let mut cache5 = sess.cache_access(&input);
        let cfg_cg = SsaBuildConfig {
            freestanding: true,
            unsigned_char: true,
            short_wchar: true,
            codegen_flags: vec!["-mcmodel=kernel".to_owned()],
            ..SsaBuildConfig::default()
        };
        let out5 = compile_modular_ssa_v3_parallel(
            Arc::clone(frontend),
            &ws,
            &ws.snapshot,
            "c11/0.3",
            &cfg_cg,
            &mut cache5,
            1,
            DiagnosticLimits::default(),
        );
        assert!(!out5.diagnostics.has_errors());
        assert_eq!(
            cache5.reuse.modules.hits, 0,
            "codegen_flags toggle must invalidate Salsa"
        );

        let _ = fs::remove_dir_all(&dir);
    }
}

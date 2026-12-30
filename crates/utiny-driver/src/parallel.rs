//! Language-agnostic wave-parallel compilation of `ModularSsaV3` and `NativeBridge` frontends.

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
use utiny_frontends::graph::find_cycles;
use utiny_frontends::graph::topo_layers_deps_first;
use utiny_frontends::registry::FrontendRegistry;
use utiny_frontends::spi::CompilationMode;
use utiny_frontends::spi::FrontendSsaUnitOutput;
use utiny_frontends::spi::LanguageFrontend;
use utiny_frontends::spi::SsaUnitCompileContext;
use utiny_ir::ssa::{SsaModule, Verified};

use std::sync::Arc;

#[allow(dead_code)]
fn _assert_send_sync(_: Arc<crate::cache::Cache>) {}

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
    pub(crate) ssa_modules: Vec<SsaModule<Verified>>,
    pub(crate) bridge_outputs: Vec<utiny_frontends::spi::BridgeCompileOutput>,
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
            sanitizers: &ctx.ssa_cfg.sanitizers,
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
    unit_deps_by_id: BTreeMap<String, utiny_db::UnitHeaderDepsInput>,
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
    external_hashes: &[(String, [u8; 32])],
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
    for (ext_path, ext_digest) in external_hashes {
        push(&mut buf, b"ext");
        push(&mut buf, ext_path.as_bytes());
        push(&mut buf, ext_digest);
    }
    buf
}

fn norm_lex(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let mut is_abs = false;
    for comp in std::path::Path::new(path).components() {
        match comp {
            std::path::Component::RootDir => is_abs = true,
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                parts.pop();
            }
            std::path::Component::Normal(s) => parts.push(s.to_str().unwrap_or("")),
            std::path::Component::Prefix(p) => parts.push(p.as_os_str().to_str().unwrap_or("")),
        }
    }
    if is_abs {
        format!("/{}", parts.join("/"))
    } else {
        parts.join("/")
    }
}

fn build_header_path_map(ws: &WorkspaceSnapshot) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for h in &ws.headers {
        map.insert(norm_lex(&h.logical_path), h.logical_path.clone());
        if let Some(ref root) = ws.root_dir {
            let joined = std::path::Path::new(root).join(&h.logical_path);
            map.insert(norm_lex(&joined.to_string_lossy()), h.logical_path.clone());
            if let Ok(canon) = joined.canonicalize() {
                map.insert(canon.to_string_lossy().into_owned(), h.logical_path.clone());
            }
        }
    }
    map
}

fn workspace_header_paths_digest(ws: &WorkspaceSnapshot) -> [u8; 32] {
    let mut paths: Vec<&str> = ws.headers.iter().map(|h| h.logical_path.as_str()).collect();
    paths.sort_unstable();
    let mut buf = Vec::new();
    let push = |b: &mut Vec<u8>, bytes: &[u8]| {
        b.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
        b.extend_from_slice(bytes);
    };
    push(&mut buf, b"utiny.hdr_paths.v1");
    for p in paths {
        push(&mut buf, p.as_bytes());
    }
    utiny_base::hash::blake3_digest(&buf)
}

type SplitUnitHeaders = (Option<Vec<utiny_db::HeaderInput>>, Vec<(String, [u8; 32])>);

fn split_unit_headers(
    included: Option<&BTreeSet<String>>,
    header_map: &BTreeMap<String, String>,
    headers_by_path: &BTreeMap<String, utiny_db::HeaderInput>,
    ws_file_digests: &BTreeMap<&str, &str>,
) -> SplitUnitHeaders {
    let Some(inc_set) = included else {
        return (None, Vec::new());
    };
    let mut ws_logical = BTreeSet::new();
    let mut ext_hashes = BTreeMap::new();
    for raw in inc_set {
        let norm = norm_lex(raw);
        let mapped = header_map
            .get(&norm)
            .or_else(|| header_map.get(raw))
            .or_else(|| {
                std::path::Path::new(raw)
                    .is_absolute()
                    .then(|| std::path::Path::new(raw).canonicalize().ok())
                    .flatten()
                    .and_then(|c| header_map.get(c.to_string_lossy().as_ref()))
            });
        if let Some(logical) = mapped {
            ws_logical.insert(logical.as_str());
        } else if let Some(&digest) = ws_file_digests
            .get(norm.as_str())
            .or_else(|| ws_file_digests.get(raw.as_str()))
        {
            ext_hashes.insert(norm, utiny_base::hash::blake3_digest(digest.as_bytes()));
        } else {
            let dig = std::fs::read(raw)
                .map(|b| utiny_base::hash::blake3_digest(&b))
                .unwrap_or_else(|_| utiny_base::hash::blake3_digest(b"\0missing"));
            ext_hashes.insert(norm, dig);
        }
    }
    let mut hdr_inputs = Vec::with_capacity(ws_logical.len());
    for logical in ws_logical {
        let Some(&inp) = headers_by_path.get(logical) else {
            return (None, Vec::new());
        };
        hdr_inputs.push(inp);
    }
    (Some(hdr_inputs), ext_hashes.into_iter().collect())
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
        unit_deps_by_id: BTreeMap::new(),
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
                Some(existing) if existing.session_fp == session_fp => existing,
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
    let mut unit_included_files: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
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
                if let Some(rec) = shared_cache.load_inlined_deps(&key, &ws_file_digests) {
                    if rec.has_included_closure && !rec.included_files.is_empty() {
                        unit_included_files.insert(mod_snap.module_id.clone(), rec.included_files);
                    }
                    for (inc, targets) in rec.deps {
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
            let discovered: Vec<(String, String, utiny_frontends::spi::UnitInlinedDiscovery)> =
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
                            (key, mod_snap.module_id, disc)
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
                                Some((key, mod_snap.module_id, disc))
                            })
                            .collect()
                    })
                };
            for (key, module_id, disc) in discovered {
                let has_included_closure = !disc.included_files.is_empty();
                if has_included_closure {
                    unit_included_files.insert(module_id, disc.included_files.clone());
                }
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
                            included_files: disc.included_files,
                            has_included_closure,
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
    let header_map = build_header_path_map(ws);
    let paths_digest = workspace_header_paths_digest(ws);
    let inlined_sources = Arc::new(inlined_targets);
    let inlined_by_includer_arc = Arc::new(inlined_by_includer);
    let mut dep_interfaces: BTreeMap<String, String> = BTreeMap::new();
    let mut verified_mods: Vec<SsaModule<Verified>> = Vec::new();
    let mut salsa_stale_recompiled = false;

    struct SsaUnitJob {
        module_id: String,
        src_input: utiny_db::SourceInput,
        deps_input: utiny_db::UnitHeaderDepsInput,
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
        state
            .unit_deps_by_id
            .entry(mid.clone())
            .or_insert_with(|| utiny_db::UnitHeaderDepsInput::new(&state.db, None, paths_digest));
    }
    if next_sources_by_id.len() != state.sources_by_id.len() {
        source_list_changed = true;
    }
    state.sources_by_id = next_sources_by_id;
    state
        .unit_deps_by_id
        .retain(|k, _| state.sources_by_id.contains_key(k));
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
            // Only trust pre-discovered closures at opt_level == 0 because
            // CFrontend::discover_unit_inlined_deps runs without `__OPTIMIZE__`.
            let scoped_inc = if ssa_cfg.opt_level == 0 {
                unit_included_files.get(&mid)
            } else {
                None
            };
            let (scoped_hdrs, ext_hashes) = split_unit_headers(
                scoped_inc,
                &header_map,
                &state.headers_by_path,
                &ws_file_digests,
            );
            let deps_input = state.unit_deps_by_id[&mid];
            if deps_input.headers(&state.db) != &scoped_hdrs {
                use utiny_db::Setter;
                deps_input.set_headers(&mut state.db).to(scoped_hdrs);
            }
            if deps_input.header_paths_digest(&state.db) != paths_digest {
                use utiny_db::Setter;
                deps_input
                    .set_header_paths_digest(&mut state.db)
                    .to(paths_digest);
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
                    &ext_hashes,
                );
                if src_input.bytes(&state.db) != &packed {
                    use utiny_db::Setter;
                    src_input.set_bytes(&mut state.db).to(packed);
                }
            }
            jobs_vec.push(SsaUnitJob {
                module_id: mid,
                src_input,
                deps_input,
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
                        let out = utiny_db::compile_unit_ir_scoped(
                            db_ref,
                            job.src_input,
                            job.deps_input,
                            ws_input,
                        );
                        (job.module_id, out)
                    })
                    .collect()
            } else {
                let db_clone = state.db.clone();
                run_in_pool(workers, move || {
                    jobs_vec
                        .into_par_iter()
                        .map_with(db_clone, |worker_db, job| {
                            let out = utiny_db::compile_unit_ir_scoped(
                                worker_db,
                                job.src_input,
                                job.deps_input,
                                ws_input,
                            );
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
                            sanitizers: &ssa_cfg.sanitizers,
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

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct CachedBridgePayload {
    module_id: String,
    source_digest: String,
    interface_digest: String,
    ssa_modules: Vec<utiny_ir::ssa::SsaModuleData>,
    artifacts: Vec<utiny_frontends::spi::BridgeArtifact>,
    abi_surface: utiny_frontends::spi::BridgeAbiSurface,
    extra_link_libs: Vec<String>,
    extra_link_args: Vec<String>,
}

const BRIDGE_CACHE_NAMESPACE: &str = "bridge_v1";
const BRIDGE_MANIFEST_FILES: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "build.rs",
    "go.mod",
    "go.sum",
    "pyproject.toml",
    "compile_commands.json",
];

fn probe_tool_version(candidates: &[&str], arg: &str) -> String {
    for prog in candidates {
        let Ok(out) = std::process::Command::new(prog)
            .env("LC_ALL", "C")
            .arg(arg)
            .stdin(std::process::Stdio::null())
            .output()
        else {
            continue;
        };
        if out.status.success() {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return format!("{prog}:{}", text.trim());
        }
    }
    "unavailable".to_owned()
}

fn bridge_tool_version_fp(profile: &str) -> String {
    use std::sync::OnceLock;
    use utiny_frontends::profiles::{LANG_CPP, LANG_GO, LANG_PYTHON, LANG_RUST, canonical_profile};
    static CPP_FP: OnceLock<String> = OnceLock::new();
    static RUST_FP: OnceLock<String> = OnceLock::new();
    static GO_FP: OnceLock<String> = OnceLock::new();
    static PY_FP: OnceLock<String> = OnceLock::new();
    match canonical_profile(profile).0 {
        LANG_CPP => {
            if let Some(ov) = std::env::var_os("UTINY_CXX").filter(|v| !v.is_empty()) {
                let s = ov.to_string_lossy();
                return probe_tool_version(&[s.as_ref()], "--version");
            }
            CPP_FP
                .get_or_init(|| probe_tool_version(&["clang++-18", "clang++"], "--version"))
                .clone()
        }
        LANG_RUST => RUST_FP
            .get_or_init(|| probe_tool_version(&["rustc"], "--version"))
            .clone(),
        LANG_GO => {
            if let Some(ov) = std::env::var_os("UTINY_GO").filter(|v| !v.is_empty()) {
                let s = ov.to_string_lossy();
                return probe_tool_version(&[s.as_ref()], "version");
            }
            GO_FP
                .get_or_init(|| probe_tool_version(&["go"], "version"))
                .clone()
        }
        LANG_PYTHON => PY_FP
            .get_or_init(|| probe_tool_version(&["python3"], "--version"))
            .clone(),
        _ => String::new(),
    }
}

fn push_hash_field(buf: &mut Vec<u8>, value: &[u8]) {
    buf.extend_from_slice(&(value.len() as u64).to_be_bytes());
    buf.extend_from_slice(value);
}

fn append_bridge_manifests(buf: &mut Vec<u8>, ws: &WorkspaceSnapshot, module: &ModuleSnapshot) {
    let Some(root_str) = ws.root_dir.as_deref() else {
        return;
    };
    let Ok(canon_root) = std::fs::canonicalize(root_str) else {
        return;
    };
    let mut dirs = vec![canon_root.clone()];
    if let Some(mod_dir) = module.dir.as_deref().filter(|d| !d.is_empty() && *d != ".") {
        if utiny_base::workspace_model::validate_logical_path(mod_dir).is_ok() {
            if let Ok(canon_mod) = std::fs::canonicalize(canon_root.join(mod_dir)) {
                if canon_mod.starts_with(&canon_root) && canon_mod != canon_root {
                    dirs.push(canon_mod);
                }
            }
        }
    }
    dirs.sort();
    dirs.dedup();
    for dir in dirs {
        for name in BRIDGE_MANIFEST_FILES {
            let candidate = dir.join(name);
            let Ok(canon_file) = std::fs::canonicalize(&candidate) else {
                continue;
            };
            if !canon_file.starts_with(&canon_root) {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&canon_file) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            if let Ok(bytes) = std::fs::read(&canon_file) {
                let rel = canon_file
                    .strip_prefix(&canon_root)
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|_| (*name).to_owned());
                push_hash_field(buf, b"mf");
                push_hash_field(buf, rel.as_bytes());
                push_hash_field(buf, &bytes);
            }
        }
    }
}

fn hash_bridge_module_sources(buf: &mut Vec<u8>, ws: &WorkspaceSnapshot, module: &ModuleSnapshot) {
    let file_map: BTreeMap<&str, &[u8]> = ws
        .snapshot
        .files
        .iter()
        .map(|f| (f.logical_path.as_str(), f.bytes.as_slice()))
        .collect();
    // NativeBridge modules (e.g. Go/Rust/Python) may embed or link transitive
    // sibling package bodies whose edits do not alter `interface_digest`, so
    // include the full (group-scoped) workspace file closure in the cache key.
    for (path, bytes) in &file_map {
        push_hash_field(buf, b"wsf");
        push_hash_field(buf, path.as_bytes());
        push_hash_field(buf, bytes);
    }
    let mut mod_files: Vec<&str> = module.files.iter().map(String::as_str).collect();
    mod_files.sort_unstable();
    mod_files.dedup();
    for path in mod_files {
        push_hash_field(buf, b"src");
        push_hash_field(buf, path.as_bytes());
        if let Some(bytes) = file_map.get(path) {
            push_hash_field(buf, bytes);
        }
    }
    let mut headers: Vec<(&str, &[u8])> = ws
        .headers
        .iter()
        .map(|hdr| (hdr.logical_path.as_str(), hdr.bytes.as_slice()))
        .collect();
    headers.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    for (path, bytes) in headers {
        push_hash_field(buf, b"hdr");
        push_hash_field(buf, path.as_bytes());
        push_hash_field(buf, bytes);
    }
}

fn hash_bridge_cfg_and_deps(
    buf: &mut Vec<u8>,
    ws: &WorkspaceSnapshot,
    module: &ModuleSnapshot,
    ssa_cfg: &SsaBuildConfig,
    tool_fp: &str,
    dep_interfaces: &BTreeMap<String, String>,
) {
    for (tag, map) in [(b"WD", &ws.defines), (b"MD", &module.defines)] {
        for (k, v) in map {
            push_hash_field(buf, tag);
            push_hash_field(buf, k.as_bytes());
            push_hash_field(buf, v.as_bytes());
        }
    }
    for (tag, list) in [
        (b"WI", &ws.include_dirs),
        (b"MI", &module.include_dirs),
        (b"FI", &ws.forced_includes),
        (b"WU", &ws.undefs),
        (b"CU", &ssa_cfg.undefs),
        (b"LD", &ssa_cfg.link_dirs),
        (b"LL", &ssa_cfg.link_libs),
        (b"SN", &ssa_cfg.sanitizers),
        (b"CG", &ssa_cfg.codegen_flags),
        (b"WC", &ws.codegen_flags),
    ] {
        for item in list {
            push_hash_field(buf, tag);
            push_hash_field(buf, item.as_bytes());
        }
    }
    use utiny_base::workspace_model::DiscoveryMode;
    let discovery_tag: &[u8] = match ws.discovery {
        DiscoveryMode::Explicit => b"explicit",
        DiscoveryMode::GoMod => b"go_mod",
        DiscoveryMode::CompileCommands => b"compile_commands",
        DiscoveryMode::PyProject => b"py_project",
        DiscoveryMode::CMake => b"c_make",
        DiscoveryMode::CargoToml => b"cargo_toml",
    };
    push_hash_field(buf, b"DSC");
    push_hash_field(buf, discovery_tag);
    push_hash_field(buf, b"MP");
    match ws.module_path.as_deref() {
        Some(mp) => {
            buf.push(1);
            push_hash_field(buf, mp.as_bytes());
        }
        None => buf.push(0),
    }
    push_hash_field(buf, b"EM");
    match ws.entry_module.as_deref() {
        Some(em) => {
            buf.push(1);
            push_hash_field(buf, em.as_bytes());
        }
        None => buf.push(0),
    }
    push_hash_field(
        buf,
        ws.language_standard.as_deref().unwrap_or("").as_bytes(),
    );
    push_hash_field(buf, ssa_cfg.target_triple.as_bytes());
    push_hash_field(buf, ssa_cfg.sysroot.as_deref().unwrap_or("").as_bytes());
    let build_kind_bytes = serde_json::to_vec(&ssa_cfg.bridge_build_kind).unwrap_or_default();
    push_hash_field(buf, &build_kind_bytes);
    buf.extend_from_slice(&[
        u8::from(ws.freestanding),
        u8::from(ws.stdlib),
        u8::from(ws.unsigned_char),
        u8::from(ws.short_wchar),
        u8::from(ssa_cfg.freestanding),
        u8::from(ssa_cfg.unsigned_char),
        u8::from(ssa_cfg.short_wchar),
        ssa_cfg.opt_level,
        u8::from(ssa_cfg.debug),
        u8::from(ssa_cfg.pic),
        u8::from(ssa_cfg.lto),
    ]);
    push_hash_field(buf, ssa_cfg.toolchain_fp.as_bytes());
    push_hash_field(buf, tool_fp.as_bytes());
    for (dep_id, iface) in dep_interfaces {
        push_hash_field(buf, b"dep");
        push_hash_field(buf, dep_id.as_bytes());
        push_hash_field(buf, iface.as_bytes());
    }
}

fn bridge_module_cache_key(
    profile: &str,
    ws: &WorkspaceSnapshot,
    module: &ModuleSnapshot,
    ssa_cfg: &SsaBuildConfig,
    is_mixed: bool,
    tool_fp: &str,
    dep_interfaces: &BTreeMap<String, String>,
) -> String {
    use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
    let mut buf = Vec::new();
    push_hash_field(&mut buf, b"utiny.bridge.v2");
    push_hash_field(&mut buf, env!("CARGO_PKG_VERSION").as_bytes());
    push_hash_field(&mut buf, crate::BUILD_ID.as_bytes());
    push_hash_field(&mut buf, DATA_MODEL_VERSION.as_bytes());
    push_hash_field(&mut buf, TYPE_RULES_VERSION.as_bytes());
    push_hash_field(&mut buf, NUMERIC_SEMANTICS_VERSION.as_bytes());
    push_hash_field(&mut buf, profile.as_bytes());
    push_hash_field(&mut buf, module.module_id.as_bytes());
    push_hash_field(&mut buf, module.language_profile.as_bytes());
    push_hash_field(&mut buf, module.dir.as_deref().unwrap_or("").as_bytes());
    buf.push(u8::from(is_mixed));
    hash_bridge_module_sources(&mut buf, ws, module);
    append_bridge_manifests(&mut buf, ws, module);
    hash_bridge_cfg_and_deps(&mut buf, ws, module, ssa_cfg, tool_fp, dep_interfaces);
    utiny_base::hash::blake3_hex(&buf)
}

fn load_cached_bridge(
    disk: &utiny_db::DiskCache,
    key: &str,
    expected_module_id: &str,
    limits: DiagnosticLimits,
) -> Option<utiny_frontends::spi::BridgeCompileOutput> {
    let env: utiny_db::TrackedOutput<Vec<u8>> = disk.load(BRIDGE_CACHE_NAMESPACE, key)?;
    let bytes = env.value?;
    let payload: CachedBridgePayload = serde_json::from_slice(&bytes).ok()?;
    if payload.module_id != expected_module_id {
        return None;
    }
    // R4/C5: never trust cached SSA IR bytes without re-running verify_ssa.
    let mut ssa_modules = Vec::with_capacity(payload.ssa_modules.len());
    for data in payload.ssa_modules {
        ssa_modules.push(utiny_ir::ssa::verify_ssa(SsaModule::from_data(data)).ok()?);
    }
    let mut diagnostics = DiagnosticBag::new(limits);
    for d in env.diagnostics {
        diagnostics.push(d);
    }
    if diagnostics.has_errors() {
        return None;
    }
    Some(utiny_frontends::spi::BridgeCompileOutput {
        module_id: payload.module_id,
        source_digest: payload.source_digest,
        interface_digest: payload.interface_digest,
        ssa_modules,
        artifacts: payload.artifacts,
        abi_surface: payload.abi_surface,
        extra_link_libs: payload.extra_link_libs,
        extra_link_args: payload.extra_link_args,
        diagnostics,
    })
}

fn store_cached_bridge(
    disk: &utiny_db::DiskCache,
    key: &str,
    out: &utiny_frontends::spi::BridgeCompileOutput,
) {
    if out.diagnostics.has_errors() {
        return;
    }
    let payload = CachedBridgePayload {
        module_id: out.module_id.clone(),
        source_digest: out.source_digest.clone(),
        interface_digest: out.interface_digest.clone(),
        ssa_modules: out.ssa_modules.iter().map(|m| m.data().clone()).collect(),
        artifacts: out.artifacts.clone(),
        abi_surface: out.abi_surface.clone(),
        extra_link_libs: out.extra_link_libs.clone(),
        extra_link_args: out.extra_link_args.clone(),
    };
    let Ok(bytes) = serde_json::to_vec(&payload) else {
        return;
    };
    let env = utiny_db::TrackedOutput {
        value: Some(bytes),
        diagnostics: out.diagnostics.items().to_vec(),
        interface_digest: utiny_base::hash::blake3_digest(out.interface_digest.as_bytes()),
    };
    let _ = disk.store(BRIDGE_CACHE_NAMESPACE, key, &env);
}

#[allow(clippy::too_many_arguments)]
fn compile_bridge_one(
    bridge: &dyn utiny_frontends::spi::UpstreamBridge,
    ws: &WorkspaceSnapshot,
    module: &ModuleSnapshot,
    profile: &str,
    ssa_cfg: &SsaBuildConfig,
    is_mixed: bool,
    tool_fp: &str,
    dep_interfaces: &BTreeMap<String, String>,
    shared_state: Option<&(dyn std::any::Any + Send + Sync)>,
    disk: Option<&utiny_db::DiskCache>,
    mode: CacheMode,
    limits: DiagnosticLimits,
) -> (utiny_frontends::spi::BridgeCompileOutput, bool) {
    let key = disk.map(|_| {
        bridge_module_cache_key(
            profile,
            ws,
            module,
            ssa_cfg,
            is_mixed,
            tool_fp,
            dep_interfaces,
        )
    });
    if mode == CacheMode::Default {
        if let (Some(cache_disk), Some(k)) = (disk, key.as_deref()) {
            if let Some(hit) = load_cached_bridge(cache_disk, k, &module.module_id, limits) {
                return (hit, true);
            }
        }
    }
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
        dep_interfaces,
        shared_state,
        is_mixed,
        limits,
    };
    let out = bridge.compile_bridge(&ctx);
    if let (Some(cache_disk), Some(k)) = (disk, key.as_deref()) {
        store_cached_bridge(cache_disk, k, &out);
    }
    (out, false)
}

/// Compiles a `NativeBridge` language group in dependency waves backed by
/// `utiny-db::DiskCache` (`bridge_v1`), re-verifying cached SSA IR and replaying
/// all warnings identically on warm cache hits.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_native_bridge_group(
    frontend: &dyn LanguageFrontend,
    ws: &WorkspaceSnapshot,
    profile: &str,
    ssa_cfg: &SsaBuildConfig,
    cache: &mut CacheAccess<'_>,
    jobs: usize,
    is_mixed: bool,
    limits: DiagnosticLimits,
) -> (
    Vec<SsaModule<Verified>>,
    Vec<utiny_frontends::spi::BridgeCompileOutput>,
    DiagnosticBag,
) {
    let workers = effective_jobs(jobs);
    cache.reuse.jobs = workers;
    let mode = cache.mode();
    let disk = cache
        .shared_cache()
        .directory
        .as_ref()
        .map(|dir| utiny_db::DiskCache::new(dir.clone(), cache.shared_cache().max_bytes));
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
    let module_deps = match frontend.extract_module_dependencies(ws) {
        Ok(deps) => deps,
        Err(ebag) => {
            bag.merge(ebag);
            return (Vec::new(), Vec::new(), bag);
        }
    };
    let Some((units_by_id, waves, module_deps)) = per_module_schedule(ws, module_deps, &mut bag)
    else {
        return (Vec::new(), Vec::new(), bag);
    };

    let shared_state = frontend.create_shared_state();
    let tool_fp = bridge_tool_version_fp(profile);
    let mut dep_interfaces: BTreeMap<String, String> = BTreeMap::new();
    let mut ssa_modules = Vec::new();
    let mut outputs = Vec::new();

    for mut wave_ids in waves {
        wave_ids.sort();
        let wave_jobs: Vec<(&ModuleSnapshot, BTreeMap<String, String>)> = wave_ids
            .iter()
            .filter_map(|mid| {
                let module = units_by_id.get(mid)?;
                let mut my_deps = BTreeMap::new();
                if let Some(deps) = module_deps.get(mid) {
                    for dep_id in deps {
                        if let Some(iface) = dep_interfaces.get(dep_id) {
                            my_deps.insert(dep_id.clone(), iface.clone());
                        }
                    }
                }
                Some((module, my_deps))
            })
            .collect();

        let mut wave_results: Vec<(utiny_frontends::spi::BridgeCompileOutput, bool)> =
            Vec::with_capacity(wave_jobs.len());
        if workers <= 1 || wave_jobs.len() <= 1 {
            for (module, my_deps) in &wave_jobs {
                wave_results.push(compile_bridge_one(
                    bridge,
                    ws,
                    module,
                    profile,
                    ssa_cfg,
                    is_mixed,
                    &tool_fp,
                    my_deps,
                    shared_state.as_deref(),
                    disk.as_ref(),
                    mode,
                    limits,
                ));
            }
        } else {
            let shared_ref = shared_state.as_deref();
            let disk_ref = disk.as_ref();
            let tool_ref = tool_fp.as_str();
            for chunk in wave_jobs.chunks(workers) {
                let chunk_out = std::thread::scope(|scope| {
                    let handles: Vec<_> = chunk
                        .iter()
                        .map(|(module, my_deps)| {
                            scope.spawn(move || {
                                compile_bridge_one(
                                    bridge, ws, module, profile, ssa_cfg, is_mixed, tool_ref,
                                    my_deps, shared_ref, disk_ref, mode, limits,
                                )
                            })
                        })
                        .collect();
                    handles
                        .into_iter()
                        .map(|h| h.join().expect("bridge worker panicked"))
                        .collect::<Vec<_>>()
                });
                wave_results.extend(chunk_out);
            }
        }

        wave_results.sort_by(|a, b| a.0.module_id.cmp(&b.0.module_id));
        for (out, hit) in wave_results {
            if hit {
                cache.reuse.modules.hits += 1;
            } else {
                cache.reuse.modules.misses += 1;
            }
            cache.reuse.modules.entries.push(ModuleReuseEntry {
                module_id: out.module_id.clone(),
                stage: "module",
                reason: if hit { "disk_hit" } else { "new_key" },
                interface_digest: out.interface_digest.clone(),
            });
            if !out.interface_digest.is_empty() {
                dep_interfaces.insert(out.module_id.clone(), out.interface_digest.clone());
            }
            ssa_modules.extend(out.ssa_modules.clone());
            bag.merge(out.diagnostics.clone());
            outputs.push(out);
        }
    }
    outputs.sort_by(|a, b| a.module_id.cmp(&b.module_id));
    ssa_modules.sort_by(|a, b| a.module_id().cmp(b.module_id()));
    (ssa_modules, outputs, bag)
}

/// Compiles every language group of a mixed workspace (`ModularSsaV3` + `NativeBridge`)
/// and merges the results in canonical `module_id` order.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_mixed_modular_parallel(
    registry: &FrontendRegistry,
    ws: &WorkspaceSnapshot,
    entry_profile: &str,
    ssa_cfg: &SsaBuildConfig,
    cache: &mut CacheAccess<'_>,
    jobs: usize,
    limits: DiagnosticLimits,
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
                CompilationMode::ModularSsaV3 => {
                    if frontend.as_ssa_unit_compiler().is_none() {
                        total_bag.push_boxed(unsupported_profile(profile, modules));
                    }
                }
                CompilationMode::NativeBridge => {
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
            },
        }
    }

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
                        cache,
                        jobs,
                        true,
                        limits,
                    );
                    ssa_modules.extend(b_ssa);
                    bridge_outputs.extend(b_out);
                    total_bag.merge(b_bag);
                }
            }
        }
    }

    ssa_modules.sort_by(|a, b| a.module_id().cmp(b.module_id()));
    bridge_outputs.sort_by(|a, b| a.module_id.cmp(&b.module_id));
    MixedModularCompileOutcome {
        ssa_modules,
        bridge_outputs,
        diagnostics: total_bag,
    }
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
        "mixed workspaces need ModularSsaV3 or NativeBridge frontends (c, c11/0.3, c23/0.4, cpp20/0.1, rust2024/0.1, py3/0.1, go1/0.3)",
    );
    diag.stage = "module_load".to_owned();
    diag.anchor = Some(format!("mixed:{profile}"));
    diag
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
    if frontend
        .as_ssa_unit_compiler()
        .is_some_and(|c| c.per_file_units())
    {
        Some(per_file_schedule(ws))
    } else {
        per_module_schedule(ws, module_deps, total_bag)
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

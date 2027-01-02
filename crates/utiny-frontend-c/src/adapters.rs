//! Unified C frontend adapter (`c` canonical language with `--std` support
//! for `c11`, `c23`, `gnu11`, and `gnu23`, plus Strategy A aliases `c11/0.2`,
//! `c11/0.3`, `c23/0.4`, and `c11-native/0.5`).
//!
//! Cuts C completely over to `preproc` + `c_v2` -> `SsaModule<Verified>`
//! (`CompilationMode::ModularSsaV3`).

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use utiny_base::diagnostic::{Applicability, Diagnostic, DiagnosticSuggestion, SuggestionBuilder};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::diagnostic_explain::ExplainRule;
use utiny_base::hash::{blake3_digest, blake3_hex};
use utiny_base::source::Snapshot;
use utiny_base::workspace_model::{
    EntrySignaturePolicy, IrVersion, ModuleSnapshot, ProfileDescriptor, TARGET_NATIVE,
    WorkspaceSnapshot,
};
use utiny_frontend_kit::TargetSpec;
use utiny_frontend_spi::profiles::{C11_NATIVE_V5_PROFILE, C23_V4_PROFILE, LANG_C};
use utiny_frontend_spi::spi::{
    CompilationMode, DiagnosticCatalog, FrontendDependencyGraph, FrontendGraphEdge,
    FrontendGraphNode, FrontendMetadata, FrontendSsaUnitOutput, LanguageFrontend,
    SsaUnitCompileContext, SsaUnitCompiler, UnitCacheInput, UnitInlinedDiscovery,
    WorkspaceDiscoverer,
};
use utiny_ir::ssa::{Linkage, SsaModule, Verified, link_ssa_modules};

use crate::c_v2::{
    CLowerConfig, CSemaConfig, attach_macro_origins_from_tokens, check_parsed, lower_checked_unit,
};
use crate::preproc::{
    CStandard, CachedHeaderProvider, FsHeaderProvider, HeaderProvider, LexedHeader, PpTokenKind,
    PreprocConfig, PreprocOutput, default_sysroot_include_dirs, lex_header_once, normalize_path,
    preprocess,
};

pub struct CFrontend;

pub type C11V2Frontend = CFrontend;
pub type C11V3Frontend = CFrontend;
pub type C23V4Frontend = CFrontend;
pub type C11NativeFrontend = CFrontend;

fn resolve_c_standard(ws: &WorkspaceSnapshot, module: Option<&ModuleSnapshot>) -> CStandard {
    if let Some(std_flag) = ws.language_standard.as_deref() {
        return match std_flag {
            "c23" | "iso9899:2024" => CStandard::C23,
            "gnu23" | "gnu2x" => CStandard::Gnu23,
            "gnu11" | "c11-native" => CStandard::Gnu11,
            _ => CStandard::C11,
        };
    }
    let profile = module
        .map(|m| m.language_profile.as_str())
        .or_else(|| ws.modules.first().map(|m| m.language_profile.as_str()))
        .unwrap_or(LANG_C);
    match profile {
        C23_V4_PROFILE => CStandard::C23,
        C11_NATIVE_V5_PROFILE => CStandard::Gnu11,
        _ => CStandard::C11,
    }
}

fn c_standard_tag(std: CStandard) -> &'static [u8] {
    match std {
        CStandard::C11 => b"c11",
        CStandard::C23 => b"c23",
        CStandard::Gnu11 => b"gnu11",
        CStandard::Gnu23 => b"gnu23",
    }
}

fn host_default_triple() -> &'static str {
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

fn resolve_target_spec(triple: &str) -> Result<TargetSpec, DiagnosticBag> {
    if let Some(spec) = TargetSpec::from_triple(triple) {
        return Ok(spec);
    }
    let mut bag = DiagnosticBag::default();
    bag.push_boxed(Diagnostic::project_config(
        "E-ABI-TARGET-UNSUPPORTED",
        format!("unsupported target triple `{triple}`"),
        "use one of: x86_64-unknown-linux-gnu, aarch64-unknown-linux-gnu, aarch64-apple-darwin, wasm32-unknown-unknown",
    ));
    Err(bag)
}

type LexedHeaderMap = std::sync::RwLock<BTreeMap<String, Arc<LexedHeader>>>;

struct WorkspaceHeaderProvider<'a> {
    memory: Arc<BTreeMap<String, String>>,
    memory_lexed: &'a LexedHeaderMap,
    fs_cache: &'a CachedHeaderProvider<FsHeaderProvider>,
}

impl HeaderProvider for WorkspaceHeaderProvider<'_> {
    fn read_header(&self, path: &str) -> Option<String> {
        let norm = normalize_path(path);
        if let Some(content) = self.memory.get(&norm) {
            return Some(content.clone());
        }
        self.fs_cache.read_header(&norm)
    }

    fn read_lexed_header(&self, path: &str) -> Option<Arc<LexedHeader>> {
        let norm = normalize_path(path);
        if let Some(content) = self.memory.get(&norm) {
            if let Ok(guard) = self.memory_lexed.read() {
                if let Some(hit) = guard.get(&norm) {
                    return Some(Arc::clone(hit));
                }
            }
            let lexed = lex_header_once(&norm, content);
            if let Ok(mut guard) = self.memory_lexed.write() {
                guard.insert(norm, Arc::clone(&lexed));
            }
            return Some(lexed);
        }
        self.fs_cache.read_lexed_header(&norm)
    }
}

fn workspace_memory_headers(ws: &WorkspaceSnapshot) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for h in &ws.headers {
        if let Ok(s) = std::str::from_utf8(&h.bytes) {
            map.insert(normalize_path(&h.logical_path), s.to_owned());
        }
    }
    // Single-translation-unit idiom: `#include "impl.c"` inlines a sibling
    // module source (clang semantics).
    for f in &ws.snapshot.files {
        if let Ok(s) = std::str::from_utf8(&f.bytes) {
            map.insert(normalize_path(&f.logical_path), s.to_owned());
        }
    }
    map
}

fn get_memory_headers(
    ws: &WorkspaceSnapshot,
    shared: Option<&CSharedState>,
) -> Arc<BTreeMap<String, String>> {
    if let Some(s) = shared {
        if let Ok(guard) = s.memory_headers_cache.lock() {
            if let Some(hit) = guard.get(&ws.snapshot.id) {
                return Arc::clone(hit);
            }
        }
    }
    let map = Arc::new(workspace_memory_headers(ws));
    if let Some(s) = shared {
        if let Ok(mut guard) = s.memory_headers_cache.lock() {
            guard.insert(ws.snapshot.id.clone(), Arc::clone(&map));
        }
    }
    map
}

fn get_memory_lexed_cache(
    ws: &WorkspaceSnapshot,
    shared: Option<&CSharedState>,
) -> Arc<LexedHeaderMap> {
    if let Some(s) = shared {
        if let Ok(guard) = s.memory_lexed_cache.lock() {
            if let Some(hit) = guard.get(&ws.snapshot.id) {
                return Arc::clone(hit);
            }
        }
    }
    let map = Arc::new(std::sync::RwLock::new(BTreeMap::new()));
    if let Some(s) = shared {
        if let Ok(mut guard) = s.memory_lexed_cache.lock() {
            return Arc::clone(
                guard
                    .entry(ws.snapshot.id.clone())
                    .or_insert_with(|| Arc::clone(&map)),
            );
        }
    }
    map
}

#[allow(clippy::too_many_arguments)]
fn build_preproc_config(
    ws: &WorkspaceSnapshot,
    module: &ModuleSnapshot,
    target: TargetSpec,
    standard: CStandard,
    sysroot: Option<&str>,
    freestanding: bool,
    opt_level: u8,
    limits: utiny_base::diagnostic::DiagnosticLimits,
) -> PreprocConfig {
    let mut cfg = PreprocConfig::new(target, standard);
    let eff_free = freestanding || ws.freestanding;
    cfg.freestanding = eff_free;
    cfg.unsigned_char = ws.unsigned_char;
    cfg.short_wchar = ws.short_wchar;
    cfg.undefs = ws.undefs.clone();
    cfg.opt_level = opt_level;
    cfg.sysroot = sysroot.map(ToOwned::to_owned);
    cfg.limits = limits;

    let mut seen_inc = BTreeSet::new();
    for inc in ws.include_dirs.iter().chain(module.include_dirs.iter()) {
        let norm = normalize_path(inc);
        if seen_inc.insert(norm.clone()) {
            cfg.include_dirs.push(norm);
        }
    }
    if ws.headers.iter().any(|h| !h.logical_path.contains('/'))
        && !cfg.quote_include_dirs.iter().any(|d| d == ".")
    {
        cfg.quote_include_dirs.push(".".to_owned());
    }
    if !eff_free && ws.stdlib {
        cfg.system_include_dirs = default_sysroot_include_dirs(&target, sysroot);
    }
    cfg.forced_includes = ws.forced_includes.clone();

    let mut defs = ws.defines.clone();
    defs.extend(module.defines.clone());
    cfg.defines = defs.into_iter().map(|(k, v)| (k, Some(v))).collect();
    cfg
}

fn collect_c_siblings(ws: &WorkspaceSnapshot) -> BTreeMap<String, String> {
    let mut sibling_norm_to_logical: BTreeMap<String, String> = BTreeMap::new();
    for m in &ws.modules {
        if utiny_frontend_spi::profiles::canonical_profile(&m.language_profile).0 == LANG_C {
            for f in &m.files {
                if f.ends_with(".c") {
                    sibling_norm_to_logical.insert(normalize_path(f), f.clone());
                }
            }
        }
    }
    sibling_norm_to_logical
}

struct CSharedState {
    fs_cache: CachedHeaderProvider<FsHeaderProvider>,
    preproc_cache: std::sync::Mutex<BTreeMap<String, (String, crate::preproc::PreprocOutput)>>,
    inlined_cache: std::sync::Mutex<BTreeMap<String, Arc<BTreeSet<String>>>>,
    memory_headers_cache: std::sync::Mutex<BTreeMap<String, Arc<BTreeMap<String, String>>>>,
    memory_lexed_cache: std::sync::Mutex<BTreeMap<String, Arc<LexedHeaderMap>>>,
    discovery_lock: std::sync::Mutex<()>,
}

fn inlined_cache_key(
    ws: &WorkspaceSnapshot,
    target_triple: &str,
    sysroot: Option<&str>,
    freestanding: bool,
    opt_level: u8,
) -> String {
    let mut buf = Vec::new();
    push_field(&mut buf, b"utiny.c.inlined.v2");
    push_field(&mut buf, ws.snapshot.id.as_bytes());
    push_field(
        &mut buf,
        ws.language_standard.as_deref().unwrap_or("").as_bytes(),
    );
    push_field(&mut buf, target_triple.as_bytes());
    push_field(&mut buf, sysroot.unwrap_or("").as_bytes());
    push_field(
        &mut buf,
        &[
            u8::from(freestanding || ws.freestanding),
            u8::from(ws.stdlib),
            u8::from(ws.unsigned_char),
            u8::from(ws.short_wchar),
            u8::from(opt_level > 0),
        ],
    );
    for u in &ws.undefs {
        push_field(&mut buf, b"U");
        push_field(&mut buf, u.as_bytes());
    }
    for m in &ws.modules {
        if utiny_frontend_spi::profiles::canonical_profile(&m.language_profile).0 == LANG_C {
            push_field(&mut buf, b"m");
            push_field(&mut buf, m.module_id.as_bytes());
            for (k, v) in &m.defines {
                push_field(&mut buf, b"D");
                push_field(&mut buf, k.as_bytes());
                push_field(&mut buf, v.as_bytes());
            }
            for inc in &m.include_dirs {
                push_field(&mut buf, b"I");
                push_field(&mut buf, inc.as_bytes());
            }
        }
    }
    blake3_hex(&buf)
}

#[allow(clippy::too_many_arguments)]
fn preproc_cache_key(
    ws: &WorkspaceSnapshot,
    module: &ModuleSnapshot,
    fpath: &str,
    target_triple: &str,
    standard: CStandard,
    sysroot: Option<&str>,
    freestanding: bool,
    opt_level: u8,
    limits: utiny_base::diagnostic::DiagnosticLimits,
) -> String {
    // Deliberately excludes module.module_id so ws.modules (discovery) and
    // per-file ModuleSnapshots (compile_ssa_unit) produce the exact same key.
    let mut buf = Vec::new();
    push_field(&mut buf, b"utiny.c.pp.v2");
    push_field(&mut buf, ws.snapshot.id.as_bytes());
    push_field(&mut buf, fpath.as_bytes());
    push_field(&mut buf, target_triple.as_bytes());
    push_field(&mut buf, c_standard_tag(standard));
    push_field(&mut buf, sysroot.unwrap_or("").as_bytes());
    push_field(
        &mut buf,
        &[
            u8::from(freestanding || ws.freestanding),
            u8::from(ws.stdlib),
            u8::from(ws.unsigned_char),
            u8::from(ws.short_wchar),
            u8::from(opt_level > 0),
        ],
    );
    for u in &ws.undefs {
        push_field(&mut buf, b"U");
        push_field(&mut buf, u.as_bytes());
    }
    push_field(&mut buf, &(limits.max_diagnostics as u64).to_be_bytes());
    push_field(&mut buf, &(limits.max_recovery_steps as u64).to_be_bytes());
    let mut defs = ws.defines.clone();
    defs.extend(module.defines.clone());
    for (k, v) in &defs {
        push_field(&mut buf, b"D");
        push_field(&mut buf, k.as_bytes());
        push_field(&mut buf, v.as_bytes());
    }
    let mut seen_inc = BTreeSet::new();
    for inc in ws.include_dirs.iter().chain(module.include_dirs.iter()) {
        let norm = normalize_path(inc);
        if seen_inc.insert(norm.clone()) {
            push_field(&mut buf, b"I");
            push_field(&mut buf, norm.as_bytes());
        }
    }
    blake3_hex(&buf)
}

fn push_field(buf: &mut Vec<u8>, bytes: &[u8]) {
    buf.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
    buf.extend_from_slice(bytes);
}

fn compute_ssa_interface_digest(module: &SsaModule<Verified>) -> String {
    let mut buf = Vec::new();
    push_field(&mut buf, b"utiny.c.ssa.iface.v3");
    let mut funcs: Vec<_> = module
        .functions()
        .iter()
        .map(|(_, f)| f)
        .filter(|f| !f.is_declaration && matches!(f.linkage, Linkage::External | Linkage::Weak))
        .collect();
    funcs.sort_by(|a, b| a.name.cmp(&b.name));
    for f in funcs {
        push_field(&mut buf, b"fn");
        push_field(&mut buf, f.name.as_bytes());
        push_field(&mut buf, format!("{:?}", f.linkage).as_bytes());
        push_field(&mut buf, format!("{:?}", f.calling_conv).as_bytes());
        push_field(&mut buf, &[u8::from(f.variadic)]);
        push_field(
            &mut buf,
            format!("{:?}", module.types().get(f.ret_ty)).as_bytes(),
        );
        for p in &f.params {
            push_field(
                &mut buf,
                format!("{:?}", module.types().get(p.ty)).as_bytes(),
            );
        }
    }
    let mut globals: Vec<_> = module
        .globals()
        .iter()
        .map(|(_, g)| g)
        .filter(|g| matches!(g.linkage, Linkage::External | Linkage::Weak))
        .collect();
    globals.sort_by(|a, b| a.name.cmp(&b.name));
    for g in globals {
        push_field(&mut buf, b"gl");
        push_field(&mut buf, g.name.as_bytes());
        push_field(&mut buf, format!("{:?}", g.linkage).as_bytes());
        push_field(&mut buf, &[u8::from(g.is_const)]);
        push_field(&mut buf, &g.align.to_be_bytes());
        push_field(
            &mut buf,
            format!("{:?}", module.types().get(g.ty)).as_bytes(),
        );
    }
    format!("blake3:{}", blake3_hex(&buf))
}

impl FrontendMetadata for CFrontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: LANG_C.to_owned(),
            language_family: LANG_C.to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V3,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: vec![".h".to_owned()],
            source_extensions: vec![".c".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::ModularSsaV3
    }
}

impl WorkspaceDiscoverer for CFrontend {
    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        let mut node_set: BTreeSet<FrontendGraphNode> = BTreeSet::new();
        let mut edge_set: BTreeSet<FrontendGraphEdge> = BTreeSet::new();
        let mut module_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();

        let target = resolve_target_spec(host_default_triple())?;
        let fs_cache = CachedHeaderProvider::new(FsHeaderProvider);
        let memory_lexed = std::sync::RwLock::new(BTreeMap::new());
        let provider = WorkspaceHeaderProvider {
            memory: Arc::new(workspace_memory_headers(ws)),
            memory_lexed: &memory_lexed,
            fs_cache: &fs_cache,
        };

        for h in &ws.headers {
            node_set.insert(FrontendGraphNode {
                id: format!("header:{}", h.logical_path),
                kind: "header",
                label: h.logical_path.clone(),
                path: Some(h.logical_path.clone()),
                module_id: None,
            });
        }

        let file_map: BTreeMap<&str, &str> = ws
            .snapshot
            .files
            .iter()
            .filter_map(|f| {
                std::str::from_utf8(&f.bytes)
                    .ok()
                    .map(|s| (f.logical_path.as_str(), s))
            })
            .collect();

        for m in &ws.modules {
            let standard = resolve_c_standard(ws, Some(m));
            let cfg = build_preproc_config(
                ws,
                m,
                target,
                standard,
                None,
                false,
                0,
                utiny_base::diagnostic::DiagnosticLimits::default(),
            );
            for f in &m.files {
                if let Some(&src) = file_map.get(f.as_str()) {
                    let pp = preprocess(f, src, &cfg, &provider);
                    let norm_self = normalize_path(f);
                    for included in pp.included_files {
                        if included == norm_self {
                            continue;
                        }
                        let to_id = format!("header:{included}");
                        node_set.insert(FrontendGraphNode {
                            id: to_id.clone(),
                            kind: "header",
                            label: included.clone(),
                            path: Some(included),
                            module_id: None,
                        });
                        edge_set.insert(FrontendGraphEdge {
                            from: format!("file:{f}"),
                            to: to_id,
                            kind: "includes",
                            source: None,
                        });
                    }
                }
            }
            module_deps.entry(m.module_id.clone()).or_default();
        }

        Ok(FrontendDependencyGraph {
            extra_nodes: node_set.into_iter().collect(),
            extra_edges: edge_set.into_iter().collect(),
            module_deps,
        })
    }

    fn extract_module_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<BTreeMap<String, Vec<String>>, DiagnosticBag> {
        Ok(ws
            .modules
            .iter()
            .map(|m| (m.module_id.clone(), Vec::new()))
            .collect())
    }
}

impl SsaUnitCompiler for CFrontend {
    fn per_file_units(&self) -> bool {
        true
    }

    fn prepare_ssa_unit_key(
        &self,
        ws: &WorkspaceSnapshot,
        module: &ModuleSnapshot,
        target_triple: &str,
        sysroot: Option<&str>,
        dep_interfaces: &BTreeMap<String, String>,
    ) -> Result<UnitCacheInput, DiagnosticBag> {
        let standard = resolve_c_standard(ws, Some(module));
        let mut h_buf = Vec::new();
        push_field(&mut h_buf, b"utiny.c.ssa.unit.key.v3");
        push_field(&mut h_buf, c_standard_tag(standard));
        push_field(&mut h_buf, module.module_id.as_bytes());
        push_field(&mut h_buf, target_triple.as_bytes());
        push_field(&mut h_buf, sysroot.unwrap_or("").as_bytes());
        push_field(&mut h_buf, &[u8::from(ws.stdlib)]);

        let mut bag = DiagnosticBag::default();
        let mut src_buf = Vec::new();
        for fpath in &module.files {
            let Some(cf) = ws.snapshot.files.iter().find(|f| f.logical_path == *fpath) else {
                bag.push_boxed(Diagnostic::project_config(
                    "E-PROJECT-MISSING-FILE",
                    format!("module file missing from workspace snapshot: {fpath}"),
                    "ensure all module files are captured in workspace snapshot",
                ));
                continue;
            };
            push_field(&mut h_buf, b"src");
            push_field(&mut h_buf, fpath.as_bytes());
            push_field(&mut h_buf, cf.digest.as_bytes());
            push_field(&mut src_buf, fpath.as_bytes());
            push_field(&mut src_buf, cf.digest.as_bytes());
        }
        if bag.has_errors() {
            return Err(bag);
        }

        let mut headers: Vec<_> = ws.headers.iter().collect();
        headers.sort_by(|a, b| a.logical_path.cmp(&b.logical_path));
        for hdr in headers {
            push_field(&mut h_buf, b"hdr");
            push_field(&mut h_buf, hdr.logical_path.as_bytes());
            push_field(&mut h_buf, hdr.digest.as_bytes());
        }

        let mut defs = ws.defines.clone();
        defs.extend(module.defines.clone());
        for (k, v) in &defs {
            push_field(&mut h_buf, b"D");
            push_field(&mut h_buf, k.as_bytes());
            push_field(&mut h_buf, v.as_bytes());
        }
        for inc in ws.include_dirs.iter().chain(module.include_dirs.iter()) {
            push_field(&mut h_buf, b"I");
            push_field(&mut h_buf, inc.as_bytes());
        }
        for fi in &ws.forced_includes {
            push_field(&mut h_buf, b"FI");
            push_field(&mut h_buf, fi.as_bytes());
        }
        for (dep_id, dep_iface) in dep_interfaces {
            push_field(&mut h_buf, b"dep");
            push_field(&mut h_buf, dep_id.as_bytes());
            push_field(&mut h_buf, dep_iface.as_bytes());
        }

        let key_bytes = blake3_digest(&h_buf).to_vec();
        let source_digest = format!("blake3:{}", blake3_hex(&src_buf));
        Ok(UnitCacheInput {
            source_digest,
            cache_key_material: key_bytes,
        })
    }

    fn discover_unit_inlined_deps(
        &self,
        ws: &WorkspaceSnapshot,
        module: &ModuleSnapshot,
        target_triple: &str,
        sysroot: Option<&str>,
        freestanding: bool,
        limits: utiny_base::diagnostic::DiagnosticLimits,
        shared_state: Option<&(dyn Any + Send + Sync)>,
    ) -> UnitInlinedDiscovery {
        self.discover_unit_inlined_deps_with_opt_impl(
            ws,
            module,
            target_triple,
            sysroot,
            freestanding,
            0,
            limits,
            shared_state,
        )
    }

    fn discover_unit_inlined_deps_with_opt(
        &self,
        ws: &WorkspaceSnapshot,
        module: &ModuleSnapshot,
        target_triple: &str,
        sysroot: Option<&str>,
        freestanding: bool,
        opt_level: u8,
        limits: utiny_base::diagnostic::DiagnosticLimits,
        shared_state: Option<&(dyn Any + Send + Sync)>,
    ) -> UnitInlinedDiscovery {
        self.discover_unit_inlined_deps_with_opt_impl(
            ws,
            module,
            target_triple,
            sysroot,
            freestanding,
            opt_level,
            limits,
            shared_state,
        )
    }

    fn seed_inlined_sources(
        &self,
        ws: &WorkspaceSnapshot,
        target_triple: &str,
        sysroot: Option<&str>,
        freestanding: bool,
        inlined: &BTreeSet<String>,
        shared_state: Option<&(dyn Any + Send + Sync)>,
    ) {
        let Ok(target) = resolve_target_spec(target_triple) else {
            return;
        };
        let Some(shared) = shared_state.and_then(|s| s.downcast_ref::<CSharedState>()) else {
            return;
        };
        let cache_key = inlined_cache_key(ws, target.triple, sysroot, freestanding, 0);
        if let Ok(mut guard) = shared.inlined_cache.lock() {
            guard.insert(cache_key, Arc::new(inlined.clone()));
        }
        if let Ok(mut pp_cache) = shared.preproc_cache.lock() {
            pp_cache.retain(|_, (fpath, _)| !inlined.contains(fpath));
        }
    }

    fn compile_ssa_unit(&self, ctx: &SsaUnitCompileContext<'_>) -> FrontendSsaUnitOutput {
        let mut bag = DiagnosticBag::new(ctx.limits);
        let target = match resolve_target_spec(ctx.target_triple) {
            Ok(t) => t,
            Err(err_bag) => {
                bag.merge(err_bag);
                return FrontendSsaUnitOutput {
                    module_id: ctx.module.module_id.clone(),
                    source_digest: String::new(),
                    interface_digest: String::new(),
                    included_files: BTreeSet::new(),
                    module: None,
                    diagnostics: bag,
                };
            }
        };

        let standard = resolve_c_standard(ctx.workspace, Some(ctx.module));
        let shared = ctx
            .shared_state
            .and_then(|s| s.downcast_ref::<CSharedState>());
        let inlined_key = inlined_cache_key(
            ctx.workspace,
            target.triple,
            ctx.sysroot,
            ctx.freestanding,
            ctx.opt_level,
        );
        let cached_inlined = shared.and_then(|s| {
            s.inlined_cache
                .lock()
                .ok()
                .and_then(|g| g.get(&inlined_key).cloned())
        });
        let inlined_units: Arc<BTreeSet<String>> = match cached_inlined {
            Some(hit) => hit,
            None => {
                let _disc_guard = shared.and_then(|s| s.discovery_lock.lock().ok());
                let recheck = shared.and_then(|s| {
                    s.inlined_cache
                        .lock()
                        .ok()
                        .and_then(|g| g.get(&inlined_key).cloned())
                });
                if let Some(hit) = recheck {
                    hit
                } else {
                    let mut set = BTreeSet::new();
                    if collect_c_siblings(ctx.workspace).len() > 1 {
                        for m in &ctx.workspace.modules {
                            if utiny_frontend_spi::profiles::canonical_profile(&m.language_profile)
                                .0
                                != LANG_C
                            {
                                continue;
                            }
                            let disc = self.discover_unit_inlined_deps_with_opt_impl(
                                ctx.workspace,
                                m,
                                target.triple,
                                ctx.sysroot,
                                ctx.freestanding,
                                ctx.opt_level,
                                ctx.limits,
                                ctx.shared_state,
                            );
                            for targets in disc.includer_to_siblings.into_values() {
                                set.extend(targets);
                            }
                        }
                    }
                    let arc_set = Arc::new(set);
                    if let Some(s) = shared {
                        if let Ok(mut guard) = s.inlined_cache.lock() {
                            guard.insert(inlined_key, Arc::clone(&arc_set));
                        }
                        if let Ok(mut pp_cache) = s.preproc_cache.lock() {
                            pp_cache.retain(|_, (fpath, _)| !arc_set.contains(fpath));
                        }
                    }
                    arc_set
                }
            }
        };

        let local_cache;
        let fs_cache = match shared {
            Some(s) => &s.fs_cache,
            None => {
                local_cache = CachedHeaderProvider::new(FsHeaderProvider);
                &local_cache
            }
        };
        let memory_lexed = get_memory_lexed_cache(ctx.workspace, shared);
        let provider = WorkspaceHeaderProvider {
            memory: get_memory_headers(ctx.workspace, shared),
            memory_lexed: &memory_lexed,
            fs_cache,
        };
        let pp_cfg = build_preproc_config(
            ctx.workspace,
            ctx.module,
            target,
            standard,
            ctx.sysroot,
            ctx.freestanding,
            ctx.opt_level,
            ctx.limits,
        );
        let mut included_files = BTreeSet::new();
        let mut lowered_modules: Vec<SsaModule<Verified>> = Vec::new();
        let mut src_buf = Vec::new();

        for fpath in &ctx.module.files {
            if inlined_units.contains(fpath) {
                continue;
            }
            let Some(cf) = ctx
                .workspace
                .snapshot
                .files
                .iter()
                .find(|f| f.logical_path == *fpath)
            else {
                bag.push_boxed(Diagnostic::project_config(
                    "E-PROJECT-MISSING-FILE",
                    format!("module file missing from workspace snapshot: {fpath}"),
                    "ensure all module files are captured in workspace snapshot",
                ));
                continue;
            };
            push_field(&mut src_buf, fpath.as_bytes());
            push_field(&mut src_buf, cf.digest.as_bytes());

            let Ok(src) = std::str::from_utf8(&cf.bytes) else {
                bag.push_boxed(Diagnostic::project_config(
                    "E-INPUT-UTF8",
                    format!("source file is not valid UTF-8: {fpath}"),
                    "save source files as UTF-8",
                ));
                continue;
            };

            let pp_key = preproc_cache_key(
                ctx.workspace,
                ctx.module,
                fpath,
                target.triple,
                standard,
                ctx.sysroot,
                ctx.freestanding,
                ctx.opt_level,
                ctx.limits,
            );
            let cached_pp = shared.and_then(|s| {
                s.preproc_cache
                    .lock()
                    .ok()?
                    .remove(&pp_key)
                    .map(|(_, pp)| pp)
            });
            let pp = cached_pp.unwrap_or_else(|| preprocess(fpath, src, &pp_cfg, &provider));
            included_files.extend(pp.included_files);
            let pp_has_errors = pp.diagnostics.has_errors();
            bag.merge(pp.diagnostics);
            if pp_has_errors {
                continue;
            }

            let mut parsed =
                crate::c_v2::parser::parse_translation_unit_with_pragmas_deferred_origins(
                    &pp.tokens,
                    &pp.pragma_visibilities,
                    target,
                    standard,
                );
            attach_macro_origins_from_tokens(&mut parsed.diagnostics, &pp.tokens);
            let parse_has_errors = parsed.diagnostics.has_errors();
            bag.merge(std::mem::take(&mut parsed.diagnostics));
            if parse_has_errors {
                continue;
            }

            let mut sema_cfg = CSemaConfig::new(target, standard);
            sema_cfg.char_unsigned = ctx.workspace.unsigned_char || target.arch == "aarch64";
            sema_cfg.short_wchar = ctx.workspace.short_wchar;
            sema_cfg.source_text = Some(std::sync::Arc::from(src));
            sema_cfg.pragma_packs = pp.pragma_packs;
            let mut checked = check_parsed(&parsed, &sema_cfg);
            attach_macro_origins_from_tokens(&mut checked.diagnostics, &pp.tokens);
            let sema_has_errors = checked.diagnostics.has_errors();
            bag.merge(std::mem::take(&mut checked.diagnostics));
            if sema_has_errors {
                continue;
            }

            let lower_cfg = CLowerConfig {
                module_id: if ctx.module.files.len() == 1 {
                    ctx.module.module_id.clone()
                } else {
                    fpath.clone()
                },
                source_file: Some(fpath.clone()),
                target,
                standard,
                freestanding: ctx.freestanding || ctx.workspace.freestanding,
                ubsan: ctx.sanitizers.iter().any(|s| s == "undefined"),
            };
            let mut lower_bag = DiagnosticBag::new(ctx.limits);
            let lowered = lower_checked_unit(&parsed.tu, &checked, &lower_cfg, &mut lower_bag);
            attach_macro_origins_from_tokens(&mut lower_bag, &pp.tokens);
            let lower_has_errors = lower_bag.has_errors();
            bag.merge(lower_bag);
            if !lower_has_errors {
                if let Some(m) = lowered {
                    lowered_modules.push(m);
                }
            }
        }

        let source_digest = format!("blake3:{}", blake3_hex(&src_buf));
        let linked = if bag.has_errors() || lowered_modules.is_empty() {
            None
        } else if lowered_modules.len() == 1 {
            lowered_modules.into_iter().next()
        } else {
            match link_ssa_modules(&ctx.module.module_id, &lowered_modules) {
                Ok(m) => Some(m),
                Err(link_bag) => {
                    bag.merge(link_bag);
                    None
                }
            }
        };

        let interface_digest = linked
            .as_ref()
            .map(compute_ssa_interface_digest)
            .unwrap_or_default();

        FrontendSsaUnitOutput {
            module_id: ctx.module.module_id.clone(),
            source_digest,
            interface_digest,
            included_files,
            module: linked,
            diagnostics: bag,
        }
    }
}

impl CFrontend {
    #[allow(clippy::too_many_arguments)]
    fn discover_unit_inlined_deps_with_opt_impl(
        &self,
        ws: &WorkspaceSnapshot,
        module: &ModuleSnapshot,
        target_triple: &str,
        sysroot: Option<&str>,
        freestanding: bool,
        opt_level: u8,
        limits: utiny_base::diagnostic::DiagnosticLimits,
        shared_state: Option<&(dyn Any + Send + Sync)>,
    ) -> UnitInlinedDiscovery {
        let Ok(target) = resolve_target_spec(target_triple) else {
            return UnitInlinedDiscovery::default();
        };
        let sibling_norm_to_logical = collect_c_siblings(ws);
        let shared = shared_state.and_then(|s| s.downcast_ref::<CSharedState>());
        let local_cache;
        let fs_cache = match shared {
            Some(s) => &s.fs_cache,
            None => {
                local_cache = CachedHeaderProvider::new(FsHeaderProvider);
                &local_cache
            }
        };
        let memory_lexed = get_memory_lexed_cache(ws, shared);
        let provider = WorkspaceHeaderProvider {
            memory: get_memory_headers(ws, shared),
            memory_lexed: &memory_lexed,
            fs_cache,
        };
        let standard = resolve_c_standard(ws, Some(module));
        let pp_cfg = build_preproc_config(
            ws,
            module,
            target,
            standard,
            sysroot,
            freestanding,
            opt_level,
            limits,
        );

        let mut discovery = UnitInlinedDiscovery::default();
        let mut all_c_preprocessed = true;
        let mut local_pps: BTreeMap<String, PreprocOutput> = BTreeMap::new();
        let mut candidate_deps: Vec<(String, String, String)> = Vec::new();
        for fpath in &module.files {
            if !fpath.ends_with(".c") {
                continue;
            }
            let Some(src) = ws
                .snapshot
                .files
                .iter()
                .find(|f| f.logical_path == *fpath)
                .and_then(|f| std::str::from_utf8(&f.bytes).ok())
            else {
                all_c_preprocessed = false;
                continue;
            };
            let pp = preprocess(fpath, src, &pp_cfg, &provider);
            if pp.diagnostics.has_errors() {
                all_c_preprocessed = false;
            }
            let norm_self = normalize_path(fpath);
            for inc in &pp.included_files {
                discovery.included_files.insert(inc.clone());
                let norm_inc = normalize_path(inc);
                if norm_inc != norm_self && sibling_norm_to_logical.len() > 1 {
                    if let Some(logical_target) = sibling_norm_to_logical.get(&norm_inc) {
                        candidate_deps.push((fpath.clone(), norm_inc, logical_target.clone()));
                    }
                }
            }
            local_pps.insert(fpath.clone(), pp);
        }
        discovery.included_closure_known = all_c_preprocessed;

        let mut extra_pps: BTreeMap<String, PreprocOutput> = BTreeMap::new();
        for (includer, norm_target, logical_target) in candidate_deps {
            let Some(includer_pp) = local_pps.get(&includer) else {
                continue;
            };
            let target_pp = if let Some(hit) = local_pps.get(&logical_target) {
                hit
            } else {
                if !extra_pps.contains_key(&logical_target) {
                    let Some(target_src) = ws
                        .snapshot
                        .files
                        .iter()
                        .find(|f| f.logical_path == logical_target)
                        .and_then(|f| std::str::from_utf8(&f.bytes).ok())
                    else {
                        continue;
                    };
                    let pp = preprocess(&logical_target, target_src, &pp_cfg, &provider);
                    extra_pps.insert(logical_target.clone(), pp);
                }
                match extra_pps.get(&logical_target) {
                    Some(pp) => pp,
                    None => continue,
                }
            };
            if is_sibling_fully_inlined(includer_pp, &norm_target, target_pp) {
                discovery
                    .includer_to_siblings
                    .entry(includer)
                    .or_default()
                    .insert(logical_target);
            }
        }

        if let Some(shared) = shared {
            if let Ok(mut pp_cache) = shared.preproc_cache.lock() {
                for (fpath, pp) in local_pps {
                    let pp_key = preproc_cache_key(
                        ws,
                        module,
                        &fpath,
                        target.triple,
                        standard,
                        sysroot,
                        freestanding,
                        opt_level,
                        limits,
                    );
                    pp_cache.insert(pp_key, (fpath, pp));
                }
            }
        }
        discovery
    }
}

fn tokens_from_file<'a>(pp: &'a PreprocOutput, norm_target: &str) -> Vec<(PpTokenKind, &'a str)> {
    let mut out = Vec::new();
    let mut last_raw: Option<&str> = None;
    let mut last_match = false;
    for tok in &pp.tokens {
        let raw = tok.loc.file.as_ref();
        let matched = if last_raw == Some(raw) {
            last_match
        } else {
            let m = normalize_path(raw) == norm_target;
            last_raw = Some(raw);
            last_match = m;
            m
        };
        if matched {
            out.push((tok.kind, tok.text.as_ref()));
        }
    }
    out
}

/// Returns `true` only when `includer_pp` reproduces the full standalone preprocessed
/// token stream and include set of `target_pp` (or when `target_pp` fails standalone).
/// Partial `#include "impl.c"` patterns (e.g. `lz4hc.c` with `LZ4_COMMONDEFS_ONLY`)
/// must NOT skip compiling `impl.c`.
fn is_sibling_fully_inlined(
    includer_pp: &PreprocOutput,
    norm_target: &str,
    target_pp: &PreprocOutput,
) -> bool {
    if target_pp.diagnostics.has_errors() {
        return true;
    }
    for inc in &target_pp.included_files {
        if !includer_pp.included_files.contains(inc) {
            return false;
        }
    }
    tokens_from_file(includer_pp, norm_target) == tokens_from_file(target_pp, norm_target)
}

impl DiagnosticCatalog for CFrontend {
    fn explain_rules(&self) -> Vec<ExplainRule> {
        let profiles = vec![
            "c".to_owned(),
            "c11/0.2".to_owned(),
            "c11/0.3".to_owned(),
            "c23/0.4".to_owned(),
            "c11-native/0.5".to_owned(),
        ];
        let specs: [(&str, &str, &str, &str, &str, &str, &str); 24] = [
            (
                "E-C-CHAR-01",
                "user_source",
                "lex",
                "invalid C character constant",
                "Character constants must contain valid UTF-8/escape sequences and at least one character.",
                "int c = '';",
                "int c = 'a';",
            ),
            (
                "E-C-CONST",
                "user_source",
                "type_check",
                "invalid compile-time constant expression in C",
                "Array bounds, enum values, case labels, and static initializers require integer or constant expressions.",
                "int x = 1; enum E { A = x };",
                "enum E { A = 1 };",
            ),
            (
                "E-C-DEPTH-01",
                "compiler_limitation",
                "parse",
                "C syntax nesting depth limit exceeded",
                "Keep nested expressions, types, and blocks within the parser recursion limit.",
                "int f(void) { return (((...))); }",
                "int f(void) { int t = 1; return t; }",
            ),
            (
                "E-C-ENUM-01",
                "user_source",
                "type_check",
                "invalid C enumerator definition",
                "Enumerator values must be valid constant integer expressions.",
                "enum E { A = 1.5 };",
                "enum E { A = 1 };",
            ),
            (
                "E-C-EXPR-01",
                "user_source",
                "parse",
                "malformed C expression",
                "Expressions must conform to ISO C11/C23 grammar rules.",
                "int f(void) { return 1 + ; }",
                "int f(void) { return 1 + 2; }",
            ),
            (
                "E-C-INIT",
                "user_source",
                "type_check",
                "invalid C initializer",
                "Initializers must match the target object type and use constant expressions at file scope.",
                "int a[] = ;",
                "int a[] = { 1, 2 };",
            ),
            (
                "E-C-NUM-01",
                "user_source",
                "lex",
                "invalid C numeric literal",
                "Integer and floating-point literals must use valid digits, prefixes, exponents, and suffixes.",
                "int x = 0x;",
                "int x = 0x10;",
            ),
            (
                "E-C-PARSE-01",
                "user_source",
                "parse",
                "unexpected token or missing delimiter in C syntax",
                "Statements and declarations must be properly terminated and balanced.",
                "int main(void) { return 0 }",
                "int main(void) { return 0; }",
            ),
            (
                "E-C-PARSE-02",
                "user_source",
                "parse",
                "invalid C declaration specifier or declarator",
                "Declarations must specify valid types, qualifiers, storage classes, and declarator syntax.",
                "int * ;",
                "int *p;",
            ),
            (
                "E-C-PARSE-03",
                "user_source",
                "parse",
                "invalid C statement syntax",
                "Control-flow and compound statements must conform to ISO C syntax.",
                "int f(void) { if 1 return 0; }",
                "int f(void) { if (1) return 0; return 1; }",
            ),
            (
                "E-C-PARSE-04",
                "user_source",
                "parse",
                "invalid C struct, union, or enum definition",
                "Tag definitions must contain valid field or enumerator declarations.",
                "struct S { int x };",
                "struct S { int x; };",
            ),
            (
                "E-C-PARSE-05",
                "user_source",
                "parse",
                "invalid C type name or cast syntax",
                "Abstract declarators and cast operands must be valid C type names.",
                "int f(void) { return (int ) ; }",
                "int f(void) { return (int)1; }",
            ),
            (
                "E-C-PARSE-06",
                "user_source",
                "parse",
                "invalid C attribute or extension syntax",
                "GNU and C23 attributes must be well-formed.",
                "__attribute__((aligned(bad))) int x;",
                "__attribute__((aligned(8))) int x;",
            ),
            (
                "E-C-PARSE-07",
                "user_source",
                "parse",
                "invalid C inline assembly syntax",
                "Inline assembly templates, constraints, and clobbers must be syntactically valid.",
                "int f(void) { asm(); return 0; }",
                "int f(void) { asm(\"\"); return 0; }",
            ),
            (
                "E-C-PREPROC",
                "user_source",
                "preprocess",
                "C preprocessor error",
                "Preprocessor directives, `#include` paths, and macro invocations must be well-formed.",
                "#include \"missing.h\"",
                "#include <stdio.h>",
            ),
            (
                "E-C-PREPROC-ERROR",
                "user_source",
                "preprocess",
                "explicit `#error` directive triggered",
                "A `#error` directive was reached during conditional compilation.",
                "#error unsupported config",
                "#define SUPPORTED 1",
            ),
            (
                "E-C-SEMA",
                "user_source",
                "type_check",
                "C semantic constraint violation",
                "Translation units must satisfy ISO C semantic rules for linkage, storage duration, and definitions.",
                "int f(void) { break; return 0; }",
                "int f(void) { while (1) break; return 0; }",
            ),
            (
                "E-C-STATIC-ASSERT",
                "user_source",
                "type_check",
                "C `_Static_assert` assertion failed",
                "The constant expression in `_Static_assert` evaluated to zero.",
                "_Static_assert(0, \"bad\");",
                "_Static_assert(1, \"ok\");",
            ),
            (
                "E-C-STR-01",
                "user_source",
                "lex",
                "invalid C string literal",
                "String literals must be properly terminated with valid escape sequences.",
                "const char *s = \"unterminated;",
                "const char *s = \"ok\";",
            ),
            (
                "E-C-TOK-01",
                "user_source",
                "lex",
                "unexpected character in C source",
                "Source tokens must consist of valid ISO C preprocessing tokens.",
                "int x = @;",
                "int x = 0;",
            ),
            (
                "E-C-TOK-02",
                "user_source",
                "lex",
                "unterminated comment or token in C source",
                "Block comments and literals must be closed before end of file.",
                "/* unterminated comment",
                "/* closed comment */",
            ),
            (
                "E-C-TYPE",
                "user_source",
                "type_check",
                "C type error or incompatible types",
                "Operands, assignments, calls, returns, and conversions must use compatible types.",
                "int f(void) { return ; }",
                "int f(void) { return 0; }",
            ),
            (
                "E-C-UNDEF",
                "user_source",
                "bind",
                "use of undeclared C identifier",
                "Declare variables, functions, labels, and typedef names before referencing them.",
                "int f(void) { return missing; }",
                "int f(void) { int missing = 0; return missing; }",
            ),
            (
                "W-C-PREPROC-WARNING",
                "user_source",
                "preprocess",
                "explicit `#warning` directive triggered",
                "A `#warning` directive was reached during conditional compilation.",
                "#warning deprecated path",
                "/* updated path */",
            ),
        ];
        specs
            .into_iter()
            .map(
                |(code, category, stage, summary, rule, bad, good)| ExplainRule {
                    explain_id: code.to_owned(),
                    code: code.to_owned(),
                    category: category.to_owned(),
                    stage: stage.to_owned(),
                    summary: summary.to_owned(),
                    rule: rule.to_owned(),
                    applicable_profiles: profiles.clone(),
                    examples: vec![utiny_base::diagnostic_explain::ExplainExample {
                        bad: bad.to_owned(),
                        good: good.to_owned(),
                        note: None,
                    }],
                },
            )
            .collect()
    }

    fn build_suggestion(
        &self,
        diagnostic: &Diagnostic,
        snapshot: &Snapshot,
    ) -> Option<DiagnosticSuggestion> {
        build_c_semicolon_suggestion(diagnostic, snapshot)
    }
}

impl LanguageFrontend for CFrontend {
    fn as_ssa_unit_compiler(&self) -> Option<&dyn SsaUnitCompiler> {
        Some(self)
    }

    fn create_shared_state(&self) -> Option<Arc<dyn Any + Send + Sync>> {
        Some(Arc::new(CSharedState {
            fs_cache: CachedHeaderProvider::new(FsHeaderProvider),
            preproc_cache: std::sync::Mutex::new(BTreeMap::new()),
            inlined_cache: std::sync::Mutex::new(BTreeMap::new()),
            memory_headers_cache: std::sync::Mutex::new(BTreeMap::new()),
            memory_lexed_cache: std::sync::Mutex::new(BTreeMap::new()),
            discovery_lock: std::sync::Mutex::new(()),
        }))
    }
}

fn build_c_semicolon_suggestion(
    diagnostic: &Diagnostic,
    snapshot: &Snapshot,
) -> Option<DiagnosticSuggestion> {
    let is_missing_semi = diagnostic.constraint_id.as_deref() == Some("syntax.return_semicolon")
        || (diagnostic.code == "E-C-PARSE-01"
            && diagnostic.message.contains("expected `;`")
            && diagnostic.message.contains("`}`"));
    if !is_missing_semi {
        return None;
    }
    let span = diagnostic.primary.as_ref()?;
    let original = snapshot
        .files
        .iter()
        .find(|f| f.logical_path == span.file)
        .and_then(|f| f.bytes.get(span.start..span.end))?;
    if original != b"}" {
        return None;
    }
    SuggestionBuilder::single_edit(
        snapshot,
        &span.file,
        span.start,
        span.start,
        ";",
        Applicability::MachineApplicable,
        "insert missing `;`",
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, RwLock};

    use utiny_base::diagnostic::DiagnosticLimits;
    use utiny_base::source::{CapturedFile, Snapshot, digest_bytes};
    use utiny_base::workspace_model::{DiscoveryMode, ModuleSnapshot, WorkspaceSnapshot};
    use utiny_frontend_spi::spi::{LanguageFrontend, SsaUnitCompileContext, SsaUnitCompiler};

    use crate::adapters::{CFrontend, CSharedState, WorkspaceHeaderProvider, inlined_cache_key};
    use crate::preproc::{CachedHeaderProvider, FsHeaderProvider, HeaderProvider};

    #[test]
    fn test_v2_w4b2_memory_header_lexed_once() {
        let mut mem = BTreeMap::new();
        mem.insert(
            "include/hot.h".to_owned(),
            "int hot_fn(int x);\n".to_owned(),
        );
        let lexed_cache = RwLock::new(BTreeMap::new());
        let fs_cache = CachedHeaderProvider::new(FsHeaderProvider);
        let provider = WorkspaceHeaderProvider {
            memory: Arc::new(mem),
            memory_lexed: &lexed_cache,
            fs_cache: &fs_cache,
        };
        let first = provider
            .read_lexed_header("include/hot.h")
            .expect("first lex");
        let second = provider
            .read_lexed_header("include/hot.h")
            .expect("second lex");
        assert!(
            Arc::ptr_eq(&first, &second),
            "memory header must be lexed once and served from cache"
        );
    }

    #[test]
    fn test_v2_w4b2_opt2_inlined_cache_populated() {
        let a_bytes = b"int fa(void) { return 1; }\n".to_vec();
        let b_bytes = b"int fb(void) { return 2; }\n".to_vec();
        let files = vec![
            CapturedFile {
                logical_path: "a.c".to_owned(),
                digest: digest_bytes(&a_bytes),
                bytes: a_bytes,
            },
            CapturedFile {
                logical_path: "b.c".to_owned(),
                digest: digest_bytes(&b_bytes),
                bytes: b_bytes,
            },
        ];
        let modules = vec![
            ModuleSnapshot {
                module_id: "a.c".to_owned(),
                language_profile: "c11-native/0.5".to_owned(),
                dir: Some(".".to_owned()),
                files: vec!["a.c".to_owned()],
                include_dirs: Vec::new(),
                defines: BTreeMap::new(),
            },
            ModuleSnapshot {
                module_id: "b.c".to_owned(),
                language_profile: "c11-native/0.5".to_owned(),
                dir: Some(".".to_owned()),
                files: vec!["b.c".to_owned()],
                include_dirs: Vec::new(),
                defines: BTreeMap::new(),
            },
        ];
        let ws = WorkspaceSnapshot {
            snapshot: Snapshot {
                id: "snap-w4b2-opt2".to_owned(),
                files,
                diagnostics: Vec::new(),
            },
            discovery: DiscoveryMode::Explicit,
            module_path: None,
            modules: modules.clone(),
            headers: Vec::new(),
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
            stdlib: false,
            entry_module: None,
            forced_includes: Vec::new(),
            language_standard: Some("gnu11".to_owned()),
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
            root_dir: None,
        };
        let fe = CFrontend;
        let shared = fe.create_shared_state().expect("shared state");
        let ctx = SsaUnitCompileContext {
            workspace: &ws,
            module: &modules[0],
            target_triple: "x86_64-unknown-linux-gnu",
            sysroot: None,
            freestanding: false,
            opt_level: 2,
            snapshot_id: "snap-w4b2-opt2",
            dep_interfaces: &BTreeMap::new(),
            shared_state: Some(shared.as_ref()),
            limits: DiagnosticLimits::default(),
            sanitizers: &[],
        };
        let out = fe.compile_ssa_unit(&ctx);
        assert!(
            !out.diagnostics.has_errors(),
            "unexpected errors: {:?}",
            out.diagnostics.items()
        );
        let c_shared = shared.downcast_ref::<CSharedState>().expect("CSharedState");
        let key_opt2 = inlined_cache_key(&ws, "x86_64-unknown-linux-gnu", None, false, 2);
        let cache = c_shared.inlined_cache.lock().expect("lock inlined_cache");
        assert!(
            cache.contains_key(&key_opt2),
            "opt_level=2 compilation must populate inlined_cache under the opt_level=2 key"
        );
    }

    // TEST-V2-W11-11A-BUG-02
    #[test]
    fn test_v2_w11_11a_bug_02_write_bitfield_const_big_endian() {
        use crate::c_v2::lower::global_init::write_bitfield_const;

        // Multi-bit within single byte: bit_off=1, width=5, val=0b10110 -> bits 1..=5 MSB-first.
        let mut buf = [0u8; 2];
        write_bitfield_const(&mut buf, 0, 1, 5, 0b10110, true);
        assert_eq!(buf, [0b0101_1000, 0x00], "single-byte BE bitfield order");

        // Cross-byte BE bitfield preserving surrounding bits.
        let mut cross = [0xFFu8; 2];
        write_bitfield_const(&mut cross, 0, 5, 6, 0b101011, true);
        assert_eq!(
            cross,
            [0b1111_1101, 0b0111_1111],
            "cross-byte BE bitfield order"
        );

        // Preserve exact LE behavior.
        let mut le = [0u8; 2];
        write_bitfield_const(&mut le, 0, 5, 6, 0b101011, false);
        assert_eq!(
            le,
            [0b0110_0000, 0b0000_0101],
            "cross-byte LE bitfield order"
        );
    }
}

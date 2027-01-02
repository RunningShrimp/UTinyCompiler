use crate::workspace::ProjectInput;
use crate::{BUILD_ID, artifact_io::publish};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use utiny_base::diagnostic::Diagnostic;
use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_base::source::digest_bytes;
use utiny_ir::ssa::{SsaModule, SsaModuleData, Verified, verify_ssa};

impl<'a> CacheAccess<'a> {
    pub(crate) fn with_jobs(
        cache: &'a Cache,
        _input: &'a ProjectInput,
        mode: CacheMode,
        jobs: usize,
        _allow_inserted_lex_spans: bool,
    ) -> Self {
        let reuse = Reuse {
            jobs: crate::parallel::effective_jobs(jobs),
            ..Default::default()
        };
        Self {
            cache,
            mode,
            jobs,
            reuse,
        }
    }

    pub(crate) fn shared_cache(&self) -> &'a Cache {
        self.cache
    }

    pub(crate) fn mode(&self) -> CacheMode {
        self.mode
    }
}

pub const DEFAULT_MAX_CACHE_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CacheMode {
    #[default]
    Default,
    Full,
}

#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct SsaUnitMemEntry {
    pub module: SsaModule<Verified>,
    pub interface_digest: String,
    pub included_file_hashes: BTreeMap<String, [u8; 32]>,
    pub warnings: Vec<Diagnostic>,
}

#[doc(hidden)]
pub type SsaMemUnits = Arc<Mutex<BTreeMap<String, SsaUnitMemEntry>>>;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SsaUnitDiskPayload {
    module_data: SsaModuleData,
    interface_digest: String,
    included_file_hashes: BTreeMap<String, [u8; 32]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct InlinedDepsRecord {
    pub(crate) deps: BTreeMap<String, BTreeSet<String>>,
    pub(crate) sibling_digests: BTreeMap<String, String>,
    pub(crate) external_file_hashes: BTreeMap<String, [u8; 32]>,
    #[serde(default)]
    pub(crate) included_files: BTreeSet<String>,
    #[serde(default)]
    pub(crate) has_included_closure: bool,
}

pub(crate) struct Cache {
    ssa_v3_units: SsaMemUnits,
    inlined_deps: Mutex<BTreeMap<String, InlinedDepsRecord>>,
    pub(crate) salsa_slot: Mutex<Option<crate::parallel::SalsaSessionState>>,
    ifaces_v3: Mutex<BTreeMap<String, InterfaceRecord>>,
    pub(crate) directory: Option<PathBuf>,
    pub(crate) max_bytes: u64,
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cache")
            .field("directory", &self.directory)
            .field("max_bytes", &self.max_bytes)
            .field(
                "salsa_warm",
                &self.salsa_slot.lock().ok().is_some_and(|g| g.is_some()),
            )
            .finish_non_exhaustive()
    }
}

impl Default for Cache {
    fn default() -> Self {
        Self {
            ssa_v3_units: Arc::new(Mutex::new(BTreeMap::new())),
            inlined_deps: Mutex::new(BTreeMap::new()),
            salsa_slot: Mutex::new(None),
            ifaces_v3: Mutex::new(BTreeMap::new()),
            directory: None,
            max_bytes: DEFAULT_MAX_CACHE_BYTES,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct InterfaceRecord {
    pub(crate) module_id: String,
    pub(crate) source_digest: String,
    pub(crate) interface_digest: String,
    digest: String,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct Reuse {
    pub hits: usize,
    pub misses: usize,
    pub files: Vec<FileReuse>,
    pub bodies: BodyReuse,
    pub modules: ModuleReuse,
    #[serde(skip_serializing)]
    pub jobs: usize,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct ModuleReuse {
    pub hits: usize,
    pub misses: usize,
    pub early_cutoffs: usize,
    pub entries: Vec<ModuleReuseEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModuleReuseEntry {
    pub module_id: String,
    pub stage: &'static str,
    pub reason: &'static str,
    pub interface_digest: String,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct BodyReuse {
    pub hits: usize,
    pub misses: usize,
    pub functions: Vec<FunctionReuse>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FunctionReuse {
    pub file: String,
    pub function: String,
    pub stage: &'static str,
    pub reason: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileReuse {
    pub file: String,
    pub stage: &'static str,
    pub reason: &'static str,
}

#[doc(hidden)]
pub struct CacheAccess<'a> {
    cache: &'a Cache,
    mode: CacheMode,
    pub jobs: usize,
    pub reuse: Reuse,
}

impl Cache {
    pub(crate) fn ssa_mem_units(&self) -> SsaMemUnits {
        Arc::clone(&self.ssa_v3_units)
    }

    pub(crate) fn ssa_v3_unit_key(
        profile: &str,
        target_triple: &str,
        unit_id: &str,
        salsa_key: &str,
        frontend_material: &[u8],
    ) -> String {
        let material_digest = utiny_base::hash::blake3_hex(frontend_material);
        let bytes = serde_json::to_vec(&(
            "utiny.ssa.v3.w5",
            env!("CARGO_PKG_VERSION"),
            BUILD_ID,
            DATA_MODEL_VERSION,
            TYPE_RULES_VERSION,
            NUMERIC_SEMANTICS_VERSION,
            profile,
            target_triple,
            unit_id,
            salsa_key,
            material_digest,
        ))
        .expect("ssa v3 unit key serializable");
        utiny_base::hash::blake3_hex(&bytes)
    }

    pub(crate) fn load_ssa_v3_unit_from(
        mem_units: &SsaMemUnits,
        disk: Option<(&Path, u64)>,
        key: &str,
    ) -> Option<(SsaModule<Verified>, String, Vec<Diagnostic>, &'static str)> {
        if let Ok(map) = mem_units.lock() {
            if let Some(entry) = map.get(key) {
                if included_files_fresh(&entry.included_file_hashes) {
                    return Some((
                        entry.module.clone(),
                        entry.interface_digest.clone(),
                        entry.warnings.clone(),
                        "session_hit",
                    ));
                }
            }
        }
        let (dir, max_bytes) = disk?;
        let disk = utiny_db::DiskCache::new(dir.join("ssa-v3"), max_bytes);
        let env: utiny_db::TrackedOutput<SsaUnitDiskPayload> = disk.load("unit", key)?;
        let payload = env.value?;
        if !included_files_fresh(&payload.included_file_hashes) {
            return None;
        }
        // R4: never trust cached IR bytes without re-running verify_ssa.
        let verified = verify_ssa(SsaModule::from_data(payload.module_data)).ok()?;
        let warnings = env.diagnostics;
        if let Ok(mut map) = mem_units.lock() {
            map.insert(
                key.to_owned(),
                SsaUnitMemEntry {
                    module: verified.clone(),
                    interface_digest: payload.interface_digest.clone(),
                    included_file_hashes: payload.included_file_hashes,
                    warnings: warnings.clone(),
                },
            );
        }
        Some((verified, payload.interface_digest, warnings, "disk_hit"))
    }

    pub(crate) fn hash_included_files(
        included_files: &BTreeSet<String>,
    ) -> BTreeMap<String, [u8; 32]> {
        let mut hashes = BTreeMap::new();
        for path in included_files {
            if let Ok(bytes) = fs::read(path) {
                hashes.insert(path.clone(), utiny_base::hash::blake3_digest(&bytes));
            }
        }
        hashes
    }

    pub(crate) fn store_ssa_v3_unit_to(
        mem_units: &SsaMemUnits,
        disk: Option<(&Path, u64)>,
        key: &str,
        module: &SsaModule<Verified>,
        interface_digest: &str,
        included_file_hashes: &BTreeMap<String, [u8; 32]>,
        warnings: &[Diagnostic],
    ) {
        if let Ok(mut map) = mem_units.lock() {
            map.insert(
                key.to_owned(),
                SsaUnitMemEntry {
                    module: module.clone(),
                    interface_digest: interface_digest.to_owned(),
                    included_file_hashes: included_file_hashes.clone(),
                    warnings: warnings.to_vec(),
                },
            );
        }
        let Some((dir, max_bytes)) = disk else {
            return;
        };
        let iface = utiny_base::hash::blake3_digest(interface_digest.as_bytes());
        let payload = SsaUnitDiskPayload {
            module_data: module.data().clone(),
            interface_digest: interface_digest.to_owned(),
            included_file_hashes: included_file_hashes.clone(),
        };
        let env = utiny_db::TrackedOutput {
            value: Some(payload),
            diagnostics: warnings.to_vec(),
            interface_digest: iface,
        };
        let disk = utiny_db::DiskCache::new(dir.join("ssa-v3"), max_bytes);
        let _ = disk.store("unit", key, &env);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn inlined_deps_key(
        profile: &str,
        target_triple: &str,
        sysroot: Option<&str>,
        freestanding: bool,
        opt_level: u8,
        ws: &utiny_base::workspace_model::WorkspaceSnapshot,
        mod_snap: &utiny_base::workspace_model::ModuleSnapshot,
        include_surface_digest: [u8; 32],
    ) -> String {
        let mut buf = Vec::new();
        let write = |buf: &mut Vec<u8>, b: &[u8]| {
            buf.extend_from_slice(&(b.len() as u64).to_be_bytes());
            buf.extend_from_slice(b);
        };
        write(&mut buf, b"utiny.inlined.v2");
        write(&mut buf, BUILD_ID.as_bytes());
        write(&mut buf, profile.as_bytes());
        write(&mut buf, mod_snap.language_profile.as_bytes());
        write(&mut buf, target_triple.as_bytes());
        write(&mut buf, sysroot.unwrap_or("").as_bytes());
        buf.extend_from_slice(&[
            u8::from(freestanding || ws.freestanding),
            opt_level,
            u8::from(ws.stdlib),
            u8::from(ws.unsigned_char),
            u8::from(ws.short_wchar),
        ]);
        for u in &ws.undefs {
            write(&mut buf, b"U");
            write(&mut buf, u.as_bytes());
        }
        for f in &ws.codegen_flags {
            write(&mut buf, b"CG");
            write(&mut buf, f.as_bytes());
        }
        write(
            &mut buf,
            ws.language_standard.as_deref().unwrap_or("").as_bytes(),
        );
        let ws_digests: BTreeMap<&str, &str> = ws
            .snapshot
            .files
            .iter()
            .map(|f| (f.logical_path.as_str(), f.digest.as_str()))
            .collect();
        for fpath in &mod_snap.files {
            write(&mut buf, b"f");
            write(&mut buf, fpath.as_bytes());
            write(
                &mut buf,
                ws_digests
                    .get(fpath.as_str())
                    .copied()
                    .unwrap_or("")
                    .as_bytes(),
            );
        }
        let mut defs = ws.defines.clone();
        defs.extend(mod_snap.defines.clone());
        for (k, v) in &defs {
            write(&mut buf, b"D");
            write(&mut buf, k.as_bytes());
            write(&mut buf, v.as_bytes());
        }
        for inc in ws.include_dirs.iter().chain(mod_snap.include_dirs.iter()) {
            write(&mut buf, b"I");
            write(&mut buf, inc.as_bytes());
        }
        for fi in &ws.forced_includes {
            write(&mut buf, b"FI");
            write(&mut buf, fi.as_bytes());
        }
        let mut headers: Vec<(&str, &str)> = ws
            .headers
            .iter()
            .map(|hdr| (hdr.logical_path.as_str(), hdr.digest.as_str()))
            .collect();
        headers.sort_by(|a, b| a.0.cmp(b.0));
        for (p, d) in headers {
            write(&mut buf, b"hdr");
            write(&mut buf, p.as_bytes());
            write(&mut buf, d.as_bytes());
        }
        write(&mut buf, b"surf");
        write(&mut buf, &include_surface_digest);
        // Track workspace source logical paths (names only, not bytes) so unrelated
        // file edits never invalidate this unit's cached inlined_deps record.
        let mut all_paths: Vec<&str> = ws
            .snapshot
            .files
            .iter()
            .map(|f| f.logical_path.as_str())
            .collect();
        all_paths.sort_unstable();
        for p in all_paths {
            write(&mut buf, b"p");
            write(&mut buf, p.as_bytes());
        }
        utiny_base::hash::blake3_hex(&buf)
    }

    pub(crate) fn load_inlined_deps(
        &self,
        key: &str,
        ws_file_digests: &BTreeMap<&str, &str>,
    ) -> Option<InlinedDepsRecord> {
        let is_fresh = |rec: &InlinedDepsRecord| -> bool {
            rec.sibling_digests
                .iter()
                .all(|(p, expected)| ws_file_digests.get(p.as_str()) == Some(&expected.as_str()))
                && included_files_fresh(&rec.external_file_hashes)
        };
        if let Ok(map) = self.inlined_deps.lock() {
            if let Some(rec) = map.get(key) {
                if is_fresh(rec) {
                    return Some(rec.clone());
                }
            }
        }
        let dir = self.directory.as_ref()?;
        let disk = utiny_db::DiskCache::new(dir.join("ssa-v3"), self.max_bytes);
        let env: utiny_db::TrackedOutput<InlinedDepsRecord> = disk.load("inlined", key)?;
        let rec = env.value?;
        if !is_fresh(&rec) {
            return None;
        }
        if let Ok(mut map) = self.inlined_deps.lock() {
            map.insert(key.to_owned(), rec.clone());
        }
        Some(rec)
    }

    pub(crate) fn store_inlined_deps(&self, key: &str, record: InlinedDepsRecord) {
        if let Ok(mut map) = self.inlined_deps.lock() {
            map.insert(key.to_owned(), record.clone());
        }
        let Some(dir) = &self.directory else {
            return;
        };
        let env = utiny_db::TrackedOutput {
            value: Some(record),
            diagnostics: Vec::new(),
            interface_digest: [0; 32],
        };
        let disk = utiny_db::DiskCache::new(dir.join("ssa-v3"), self.max_bytes);
        let _ = disk.store("inlined", key, &env);
    }

    fn v3_iface_key(profile: &str, module_id: &str) -> String {
        let bytes = serde_json::to_vec(&(
            "utiny.iface.v3",
            env!("CARGO_PKG_VERSION"),
            BUILD_ID,
            DATA_MODEL_VERSION,
            TYPE_RULES_VERSION,
            NUMERIC_SEMANTICS_VERSION,
            profile,
            module_id,
        ))
        .expect("v3 iface key serializable");
        digest_bytes(&bytes)[7..].to_owned()
    }

    pub(crate) fn load_v3_interface(
        &self,
        profile: &str,
        module_id: &str,
    ) -> Option<InterfaceRecord> {
        let key = Self::v3_iface_key(profile, module_id);
        if let Ok(map) = self.ifaces_v3.lock() {
            if let Some(rec) = map.get(&key) {
                return Some(rec.clone());
            }
        }
        let dir = self.directory.as_ref()?;
        let path = dir.join("v3").join("iface").join(format!("{key}.json"));
        let mut bytes = Vec::new();
        let file = File::open(&path).ok()?;
        file.take(1024 * 1024).read_to_end(&mut bytes).ok()?;
        let rec: InterfaceRecord = serde_json::from_slice(&bytes).ok()?;
        let expected =
            iface_record_digest(&rec.module_id, &rec.source_digest, &rec.interface_digest);
        if rec.module_id != module_id || rec.digest != expected {
            return None;
        }
        if let Ok(mut map) = self.ifaces_v3.lock() {
            map.insert(key, rec.clone());
        }
        Some(rec)
    }

    pub(crate) fn store_v3_interface(
        &self,
        profile: &str,
        module_id: &str,
        source_digest: &str,
        interface_digest: &str,
    ) {
        let key = Self::v3_iface_key(profile, module_id);
        let rec = InterfaceRecord {
            module_id: module_id.to_owned(),
            source_digest: source_digest.to_owned(),
            interface_digest: interface_digest.to_owned(),
            digest: iface_record_digest(module_id, source_digest, interface_digest),
        };
        if let Ok(mut map) = self.ifaces_v3.lock() {
            map.insert(key.clone(), rec.clone());
        }
        let Some(dir) = &self.directory else {
            return;
        };
        let Ok(encoded) = serde_json::to_vec(&rec) else {
            return;
        };
        let iface_dir = dir.join("v3").join("iface");
        if fs::create_dir_all(&iface_dir).is_ok() {
            let _ = publish(&iface_dir.join(format!("{key}.json")), &encoded);
        }
    }
}

fn iface_record_digest(module_id: &str, source_digest: &str, interface_digest: &str) -> String {
    let bytes = serde_json::to_vec(&(module_id, source_digest, interface_digest))
        .expect("iface record fields serializable");
    digest_bytes(&bytes)
}

pub(crate) fn included_files_fresh(hashes: &BTreeMap<String, [u8; 32]>) -> bool {
    hashes.iter().all(|(path, expected)| {
        fs::read(path)
            .ok()
            .is_some_and(|bytes| utiny_base::hash::blake3_digest(&bytes) == *expected)
    })
}

const MAX_INCLUDE_SURFACE_DEPTH: usize = 8;
const MAX_INCLUDE_SURFACE_ENTRIES: usize = 8_192;

fn push_len_prefixed(buf: &mut Vec<u8>, bytes: &[u8]) {
    buf.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
    buf.extend_from_slice(bytes);
}

fn walk_include_surface_dir(
    dir: &Path,
    inc_idx: usize,
    rel_prefix: &str,
    depth: usize,
    entries_seen: &mut usize,
    truncated: &mut bool,
    out: &mut Vec<(usize, String, u8, Vec<u8>)>,
) {
    if *truncated {
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<(std::ffi::OsString, PathBuf, fs::FileType)> = read_dir
        .flatten()
        .filter_map(|e| {
            let ft = e.file_type().ok()?;
            Some((e.file_name(), e.path(), ft))
        })
        .collect();
    children.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, path, ft) in children {
        if *entries_seen >= MAX_INCLUDE_SURFACE_ENTRIES {
            *truncated = true;
            return;
        }
        let name_str = name.to_string_lossy();
        let rel = if rel_prefix.is_empty() {
            name_str.into_owned()
        } else {
            format!("{rel_prefix}/{name_str}")
        };
        *entries_seen += 1;
        if ft.is_symlink() {
            let target = fs::read_link(&path)
                .map(|p| p.as_os_str().to_string_lossy().into_owned().into_bytes())
                .unwrap_or_default();
            out.push((inc_idx, rel, b'L', target));
        } else if ft.is_dir() {
            out.push((inc_idx, rel.clone(), b'D', Vec::new()));
            if depth < MAX_INCLUDE_SURFACE_DEPTH {
                walk_include_surface_dir(
                    &path,
                    inc_idx,
                    &rel,
                    depth + 1,
                    entries_seen,
                    truncated,
                    out,
                );
                if *truncated {
                    return;
                }
            } else {
                *truncated = true;
                return;
            }
        } else if ft.is_file() {
            out.push((inc_idx, rel, b'F', Vec::new()));
        }
    }
}

fn normalize_lexical_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(comp);
                }
            }
            other => out.push(other),
        }
    }
    out
}

#[doc(hidden)]
pub fn include_surface_paths_digest(
    ws: &utiny_base::workspace_model::WorkspaceSnapshot,
) -> Option<[u8; 32]> {
    let mut buf = Vec::new();
    push_len_prefixed(&mut buf, b"utiny.inc_surface.v2");
    let mut header_paths: Vec<&str> = ws.headers.iter().map(|h| h.logical_path.as_str()).collect();
    header_paths.sort_unstable();
    for p in header_paths {
        push_len_prefixed(&mut buf, b"H");
        push_len_prefixed(&mut buf, p.as_bytes());
    }
    let mut entries = Vec::new();
    let mut entries_seen = 0usize;
    let mut truncated = false;
    let mut seen_dirs: BTreeSet<PathBuf> = BTreeSet::new();
    let all_include_dirs = ws
        .include_dirs
        .iter()
        .chain(ws.modules.iter().flat_map(|m| m.include_dirs.iter()));
    let mut inc_idx = 0usize;
    for inc in all_include_dirs {
        let trimmed = inc.trim();
        let raw_path = if trimmed.is_empty() || trimmed == "." {
            match ws.root_dir.as_deref() {
                Some(root) => PathBuf::from(root),
                None => continue,
            }
        } else {
            let p = Path::new(trimmed);
            if p.is_absolute() {
                p.to_path_buf()
            } else if let Some(root) = ws.root_dir.as_deref() {
                Path::new(root).join(p)
            } else {
                continue;
            }
        };
        let dir_path =
            fs::canonicalize(&raw_path).unwrap_or_else(|_| normalize_lexical_path(&raw_path));
        if !seen_dirs.insert(dir_path.clone()) {
            continue;
        }
        push_len_prefixed(&mut buf, b"I");
        push_len_prefixed(&mut buf, &(inc_idx as u64).to_be_bytes());
        push_len_prefixed(&mut buf, dir_path.to_string_lossy().as_bytes());
        walk_include_surface_dir(
            &dir_path,
            inc_idx,
            "",
            0,
            &mut entries_seen,
            &mut truncated,
            &mut entries,
        );
        if truncated {
            return None;
        }
        inc_idx += 1;
    }
    entries.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.cmp(&b.3))
    });
    for (inc_idx, rel, kind, target) in entries {
        push_len_prefixed(&mut buf, &[kind]);
        push_len_prefixed(&mut buf, &(inc_idx as u64).to_be_bytes());
        push_len_prefixed(&mut buf, rel.as_bytes());
        if kind == b'L' {
            push_len_prefixed(&mut buf, &target);
        }
    }
    Some(utiny_base::hash::blake3_digest(&buf))
}

pub(crate) fn rust_bridge_tool_fp(default_probe: impl FnOnce() -> String) -> String {
    let backend = std::env::var_os("UTINY_RUST_CODEGEN_BACKEND").filter(|v| !v.is_empty());
    let toolchain = std::env::var_os("UTINY_RUST_TOOLCHAIN").filter(|v| !v.is_empty());
    if backend.is_none() && toolchain.is_none() {
        return default_probe();
    }
    let mut parts = Vec::new();
    if let Some(tc) = toolchain {
        let tc_s = tc.to_string_lossy().into_owned();
        let out = if tc_s.contains(std::path::MAIN_SEPARATOR) || Path::new(&tc_s).is_file() {
            std::process::Command::new(&tc_s).arg("--version").output()
        } else {
            let arg = if tc_s.starts_with('+') {
                tc_s.clone()
            } else {
                format!("+{tc_s}")
            };
            std::process::Command::new("rustc")
                .args([arg.as_str(), "--version"])
                .output()
        };
        let ver = out
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_else(|| "unavailable".to_owned());
        parts.push(format!("tc={tc_s}:{ver}"));
    } else {
        parts.push(format!("tc=default:{}", default_probe()));
    }
    if let Some(be) = backend {
        let be_path = PathBuf::from(&be);
        let be_fp = fs::read(&be_path)
            .map(|bytes| digest_bytes(&bytes))
            .unwrap_or_else(|_| "missing".to_owned());
        parts.push(format!("backend={}@{be_fp}", be_path.to_string_lossy()));
    }
    parts.join("|")
}

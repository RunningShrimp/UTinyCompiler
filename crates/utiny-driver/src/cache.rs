use crate::workspace::ProjectInput;
use crate::{BUILD_ID, artifact_io::publish};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use utiny_base::diagnostic::Diagnostic;
use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_base::source::{CapturedFile, Snapshot, digest_bytes};
use utiny_frontends::{BodyCacheV2, CachedBodyV2, LexCache, TokenSpans};
use utiny_ir::ssa::{SsaModule, SsaModuleData, Verified, verify_ssa};
use utiny_ir::v2::{ModuleArtifact, VerifiedModuleIrV2};

// --- body_access ---
impl BodyAccessV2<'_> {
    fn key(&self, file: &str, function: &str, emit_ir: bool, collect_facts: bool) -> BodyKey {
        let source = if let Some(d) = self.synthetic_digests.get(file) {
            d.clone()
        } else {
            let files = &self.snapshot.files;
            match files.binary_search_by(|item| item.logical_path.as_str().cmp(file)) {
                Ok(index) => files[index].digest.clone(),
                Err(_) => digest_bytes(file.as_bytes()),
            }
        };
        BodyKey {
            environment: self.environment.clone(),
            file: file.to_owned(),
            source,
            function: function.to_owned(),
            emit_ir,
            collect_facts,
        }
    }

    fn remember(&mut self, key: BodyKey, body: Arc<CachedBodyV2>) {
        if self.pending.len() < MAX_BODIES_PER_SNAPSHOT {
            self.pending.insert(key, body);
        }
    }

    fn commit(self) {
        if self.pending.is_empty() {
            return;
        }
        for (key, body) in &self.pending {
            self.cache.store_v3_body(key, body.as_ref());
        }
        let Ok(mut baselines) = self.cache.bodies_v2.lock() else {
            return;
        };
        let baseline = baselines
            .iter_mut()
            .find(|baseline| baseline.snapshot == self.snapshot.id);
        if let Some(baseline) = baseline {
            baseline.generation = baseline.generation.max(self.generation);
            for (key, body) in self.pending {
                if baseline.entries.len() == MAX_BODIES_PER_SNAPSHOT {
                    break;
                }
                baseline.entries.insert(key, body);
            }
        } else {
            baselines.push(BodyBaselineV2 {
                snapshot: self.snapshot.id.clone(),
                generation: self.generation,
                entries: self.pending,
            });
            if baselines.len() > 2 {
                baselines.sort_unstable_by_key(|baseline| baseline.generation);
                baselines.remove(0);
            }
        }
    }
}

impl BodyCacheV2 for BodyAccessV2<'_> {
    fn prepare(&mut self, declaration_environment: &[u8]) {
        if self.mode == CacheMode::Default {
            self.environment = digest_bytes(declaration_environment);
        }
    }

    fn register_synthetic_files(&mut self, files: &[CapturedFile]) {
        for f in files {
            self.synthetic_digests
                .insert(f.logical_path.clone(), f.digest.clone());
        }
    }

    fn load_body(
        &mut self,
        file: &str,
        function: &str,
        emit_ir: bool,
        collect_facts: bool,
    ) -> Option<CachedBodyV2> {
        let mut reason = if self.mode == CacheMode::Full {
            "forced_full"
        } else {
            "new_key"
        };
        let body = if self.mode == CacheMode::Default {
            let key = self.key(file, function, emit_ir, collect_facts);
            let mem_hit = self.cache.bodies_v2.lock().ok().and_then(|baselines| {
                baselines
                    .iter()
                    .find_map(|baseline| baseline.entries.get(&key).cloned())
            });
            if let Some(body) = mem_hit {
                reason = "session_hit";
                self.remember(key, Arc::clone(&body));
                Some(body)
            } else if let Some(disk_body) = self.cache.load_v3_body(&key) {
                reason = "disk_hit";
                let arc = Arc::new(disk_body);
                self.remember(key, Arc::clone(&arc));
                Some(arc)
            } else {
                None
            }
        } else {
            None
        };
        self.reuse.hits += usize::from(body.is_some());
        self.reuse.misses += usize::from(body.is_none());
        self.reuse.functions.push(FunctionReuse {
            file: file.to_owned(),
            function: function.to_owned(),
            stage: if emit_ir { "lower" } else { "type_check" },
            reason,
        });
        body.as_deref().cloned()
    }

    fn store_body(
        &mut self,
        file: &str,
        function: &str,
        emit_ir: bool,
        collect_facts: bool,
        body: CachedBodyV2,
    ) {
        if self.mode == CacheMode::Default {
            let key = self.key(file, function, emit_ir, collect_facts);
            self.remember(key, Arc::new(body));
        }
    }
}

impl LexCache for CacheAccess<'_> {
    fn load(&mut self, file: &CapturedFile) -> Option<TokenSpans> {
        if self.mode == CacheMode::Full {
            self.record(file, "forced_full", false);
            return None;
        }
        let key = self.key(file);
        let entry = self.cache.entries.lock().ok().and_then(|mut entries| {
            let entry = entries.get_mut(&key)?;
            entry.generation = self.generation;
            Some(Arc::clone(&entry.spans))
        });
        if let Some(spans) = entry {
            self.record(file, "session_hit", true);
            return Some((*spans).clone());
        }
        match self
            .cache
            .directory
            .as_ref()
            .map_or(Err("new_key"), |dir| self.read_disk(dir, &key, file))
        {
            Ok(spans) => {
                self.remember(key, spans.clone());
                self.record(file, "disk_hit", true);
                Some(spans)
            }
            Err(reason) => {
                self.record(file, reason, false);
                None
            }
        }
    }

    fn store(&mut self, file: &CapturedFile, spans: TokenSpans) {
        if self.mode == CacheMode::Full || std::mem::size_of_val(spans.as_slice()) > MAX_ENTRY {
            return;
        }
        let key = self.key(file);
        if let Some(directory) = &self.cache.directory {
            let entry = DiskEntry {
                digest: spans_digest(&key, &spans),
                key: key.clone(),
                spans: spans.clone(),
            };
            if let Ok(encoded) = serde_json::to_vec(&entry) {
                if encoded.len() <= MAX_ENTRY
                    && fs::create_dir_all(directory).is_ok()
                    && publish(&directory.join(format!("{key}.json")), &encoded).is_ok()
                {
                    trim_disk(directory);
                }
            }
        }
        self.remember(key, spans);
    }
}

fn memory_size(entry: &MemoryEntry) -> u64 {
    std::mem::size_of_val(entry.spans.as_slice()) as u64 + 128
}

fn spans_digest(key: &str, spans: &TokenSpans) -> String {
    digest_bytes(&serde_json::to_vec(&(key, spans)).expect("token spans are serializable"))
}

fn valid_spans(source: &str, spans: &TokenSpans, allow_inserted: bool) -> bool {
    let mut previous = 0;
    spans.iter().all(|&(start, end)| {
        if start < previous || (start == end && !allow_inserted) || source.get(start..end).is_none()
        {
            return false;
        }
        previous = end;
        true
    })
}

// --- cache_access ---
impl<'a> CacheAccess<'a> {
    pub(crate) fn with_jobs(
        cache: &'a Cache,
        input: &'a ProjectInput,
        mode: CacheMode,
        jobs: usize,
        allow_inserted_lex_spans: bool,
    ) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static GENERATION: AtomicU64 = AtomicU64::new(1);
        let reuse = Reuse {
            jobs: crate::parallel::effective_jobs(jobs),
            ..Default::default()
        };
        Self {
            cache,
            input,
            mode,
            generation: GENERATION.fetch_add(1, Ordering::Relaxed),
            allow_inserted_lex_spans,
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

    pub(crate) fn with_bodies_v2<T, E>(
        &mut self,
        snapshot: &Snapshot,
        analyze: impl FnOnce(&mut dyn LexCache, &mut dyn BodyCacheV2) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut reuse = std::mem::take(&mut self.reuse.bodies);
        let mut bodies = BodyAccessV2 {
            cache: self.cache,
            snapshot,
            synthetic_digests: BTreeMap::new(),
            mode: self.mode,
            generation: self.generation,
            environment: String::new(),
            pending: BTreeMap::new(),
            reuse: &mut reuse,
        };
        let result = analyze(self, &mut bodies);
        if result.is_ok() {
            bodies.commit();
        }
        self.reuse.bodies = reuse;
        result
    }

    fn key(&self, file: &CapturedFile) -> String {
        let bytes = serde_json::to_vec(&(
            "utiny.lex.v2",
            env!("CARGO_PKG_VERSION"),
            BUILD_ID,
            DATA_MODEL_VERSION,
            TYPE_RULES_VERSION,
            NUMERIC_SEMANTICS_VERSION,
            &self.input.manifest.language_profile,
            &self.input.manifest.target,
            &file.logical_path,
            &file.digest,
        ))
        .expect("v2 cache key fields are serializable");
        digest_bytes(&bytes)[7..].to_owned()
    }

    fn record(&mut self, file: &CapturedFile, reason: &'static str, hit: bool) {
        self.reuse.hits += usize::from(hit);
        self.reuse.misses += usize::from(!hit);
        self.reuse.files.push(FileReuse {
            file: file.logical_path.clone(),
            stage: "lex",
            reason,
        });
    }

    fn remember(&self, key: String, spans: TokenSpans) {
        let Ok(mut entries) = self.cache.entries.lock() else {
            return;
        };
        entries.insert(
            key,
            MemoryEntry {
                generation: self.generation,
                spans: Arc::new(spans),
            },
        );
        let mut bytes = entries.values().map(memory_size).sum::<u64>();
        while bytes > MAX_TOTAL {
            let Some(key) = entries
                .iter()
                .min_by_key(|(_, entry)| entry.generation)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            bytes -= memory_size(&entries.remove(&key).expect("selected entry exists"));
        }
    }

    fn read_disk(
        &self,
        directory: &Path,
        key: &str,
        file: &CapturedFile,
    ) -> Result<TokenSpans, &'static str> {
        let path = directory.join(format!("{key}.json"));
        let mut bytes = Vec::new();
        let opened = File::open(path).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => "new_key",
            _ => "unreadable_entry",
        })?;
        opened
            .take(MAX_ENTRY as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "unreadable_entry")?;
        if bytes.len() > MAX_ENTRY {
            return Err("invalid_entry");
        }
        let entry: DiskEntry = serde_json::from_slice(&bytes).map_err(|_| "invalid_entry")?;
        let source = std::str::from_utf8(&file.bytes).map_err(|_| "invalid_entry")?;
        if entry.key != key
            || entry.digest != spans_digest(key, &entry.spans)
            || !valid_spans(source, &entry.spans, self.allow_inserted_lex_spans)
        {
            return Err("invalid_entry");
        }
        Ok(entry.spans)
    }
}

// --- default_max_cache_bytes ---
pub const DEFAULT_MAX_CACHE_BYTES: u64 = 512 * 1024 * 1024;

const MAX_ENTRY: usize = 32 * 1024 * 1024;

const MAX_TOTAL: u64 = 64 * 1024 * 1024;

const MAX_BODIES_PER_SNAPSHOT: usize = 1_000_000;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CacheMode {
    #[default]
    Default,
    Full,
}

#[derive(Debug, Clone)]
pub(crate) struct SsaUnitMemEntry {
    pub(crate) module: SsaModule<Verified>,
    pub(crate) interface_digest: String,
    pub(crate) included_file_hashes: BTreeMap<String, [u8; 32]>,
    pub(crate) warnings: Vec<Diagnostic>,
}

pub(crate) type SsaMemUnits = Arc<Mutex<BTreeMap<String, SsaUnitMemEntry>>>;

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
}

pub(crate) struct Cache {
    entries: Mutex<BTreeMap<String, MemoryEntry>>,
    bodies_v2: Mutex<Vec<BodyBaselineV2>>,
    modules_v3: Mutex<BTreeMap<String, (VerifiedModuleIrV2, Vec<Diagnostic>)>>,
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
            entries: Mutex::new(BTreeMap::new()),
            bodies_v2: Mutex::new(Vec::new()),
            modules_v3: Mutex::new(BTreeMap::new()),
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

#[derive(Serialize, Deserialize)]
struct DiskBodyEntryV2 {
    key: String,
    digest: String,
    body: CachedBodyV2,
}

#[derive(Debug)]
struct MemoryEntry {
    generation: u64,
    spans: Arc<TokenSpans>,
}

#[derive(Serialize, Deserialize)]
struct DiskEntry {
    key: String,
    digest: String,
    spans: TokenSpans,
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

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct BodyKey {
    environment: String,
    file: String,
    source: String,
    function: String,
    emit_ir: bool,
    collect_facts: bool,
}

#[derive(Debug)]
struct BodyBaselineV2 {
    snapshot: String,
    generation: u64,
    entries: BTreeMap<BodyKey, Arc<CachedBodyV2>>,
}

pub(crate) struct BodyAccessV2<'a> {
    cache: &'a Cache,
    snapshot: &'a Snapshot,
    synthetic_digests: BTreeMap<String, String>,
    mode: CacheMode,
    generation: u64,
    environment: String,
    pending: BTreeMap<BodyKey, Arc<CachedBodyV2>>,
    reuse: &'a mut BodyReuse,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileReuse {
    pub file: String,
    pub stage: &'static str,
    pub reason: &'static str,
}

pub(crate) struct CacheAccess<'a> {
    cache: &'a Cache,
    input: &'a ProjectInput,
    mode: CacheMode,
    generation: u64,
    allow_inserted_lex_spans: bool,
    pub(crate) jobs: usize,
    pub(crate) reuse: Reuse,
}

// --- trim_disk_fn ---
fn trim_disk(directory: &Path) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut files = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let key = name.to_str()?.strip_suffix(".json")?;
            if key.len() != 64 || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return None;
            }
            let metadata = entry.metadata().ok()?;
            metadata
                .is_file()
                .then(|| (metadata.modified().ok(), entry.path(), metadata.len()))
        })
        .collect::<Vec<_>>();
    let mut total = files.iter().map(|(_, _, size)| size).sum::<u64>();
    if total <= MAX_TOTAL {
        return;
    }
    files.sort_unstable();
    for (_, path, size) in files {
        if total <= MAX_TOTAL {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total -= size;
        }
    }
}

impl Cache {
    pub(crate) fn v3_module_key(
        &self,
        profile: &str,
        target: &str,
        logical_path: &str,
        key_material: &[u8],
    ) -> String {
        let material_digest = utiny_base::hash::blake3_hex(key_material);
        let bytes = serde_json::to_vec(&(
            "utiny.mod.v3",
            env!("CARGO_PKG_VERSION"),
            BUILD_ID,
            DATA_MODEL_VERSION,
            TYPE_RULES_VERSION,
            NUMERIC_SEMANTICS_VERSION,
            profile,
            target,
            logical_path,
            material_digest,
        ))
        .expect("v3 module key serializable");
        utiny_base::hash::blake3_hex(&bytes)
    }

    pub(crate) fn load_v3_module(
        &self,
        key: &str,
    ) -> Option<(VerifiedModuleIrV2, Vec<Diagnostic>, &'static str)> {
        if let Ok(mods) = self.modules_v3.lock() {
            if let Some((m, warnings)) = mods.get(key) {
                return Some((m.clone(), warnings.clone(), "session_hit"));
            }
        }
        let dir = self.directory.as_ref()?;
        let disk = utiny_db::DiskCache::new(dir.join("v3"), self.max_bytes);
        let env: utiny_db::TrackedOutput<Vec<u8>> = disk.load("mod", key)?;
        let bytes = env.value?;
        if bytes.len() > MAX_ENTRY {
            return None;
        }
        let vmod = ModuleArtifact::decode_and_verify(&bytes).ok()?;
        let warnings = env.diagnostics;
        if let Ok(mut mods) = self.modules_v3.lock() {
            mods.insert(key.to_owned(), (vmod.clone(), warnings.clone()));
        }
        Some((vmod, warnings, "disk_hit"))
    }

    pub(crate) fn store_v3_module(
        &self,
        key: &str,
        vmod: &VerifiedModuleIrV2,
        warnings: &[Diagnostic],
    ) {
        if let Ok(mut mods) = self.modules_v3.lock() {
            mods.insert(key.to_owned(), (vmod.clone(), warnings.to_vec()));
        }
        let Some(dir) = &self.directory else {
            return;
        };
        let artifact = ModuleArtifact::from_verified(vmod);
        let Ok(encoded) = artifact.encode() else {
            return;
        };
        if encoded.len() > MAX_ENTRY {
            return;
        }
        let iface = utiny_base::hash::blake3_digest(vmod.module().interface_digest.as_bytes());
        let env = utiny_db::TrackedOutput {
            value: Some(encoded),
            diagnostics: warnings.to_vec(),
            interface_digest: iface,
        };
        let disk = utiny_db::DiskCache::new(dir.join("v3"), self.max_bytes);
        let _ = disk.store("mod", key, &env);
    }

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
            "utiny.ssa.v3",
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
        ws: &utiny_base::workspace_model::WorkspaceSnapshot,
        mod_snap: &utiny_base::workspace_model::ModuleSnapshot,
    ) -> String {
        let mut buf = Vec::new();
        let write = |buf: &mut Vec<u8>, b: &[u8]| {
            buf.extend_from_slice(&(b.len() as u64).to_be_bytes());
            buf.extend_from_slice(b);
        };
        write(&mut buf, b"utiny.inlined.v1");
        write(&mut buf, BUILD_ID.as_bytes());
        write(&mut buf, profile.as_bytes());
        write(&mut buf, mod_snap.language_profile.as_bytes());
        write(&mut buf, target_triple.as_bytes());
        write(&mut buf, sysroot.unwrap_or("").as_bytes());
        buf.extend_from_slice(&[
            u8::from(freestanding || ws.freestanding),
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
    ) -> Option<BTreeMap<String, BTreeSet<String>>> {
        let is_fresh = |rec: &InlinedDepsRecord| -> bool {
            rec.sibling_digests
                .iter()
                .all(|(p, expected)| ws_file_digests.get(p.as_str()) == Some(&expected.as_str()))
                && included_files_fresh(&rec.external_file_hashes)
        };
        if let Ok(map) = self.inlined_deps.lock() {
            if let Some(rec) = map.get(key) {
                if is_fresh(rec) {
                    return Some(rec.deps.clone());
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
        let deps = rec.deps.clone();
        if let Ok(mut map) = self.inlined_deps.lock() {
            map.insert(key.to_owned(), rec);
        }
        Some(deps)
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

    fn v3_body_key(key: &BodyKey) -> String {
        let bytes = serde_json::to_vec(&(
            "utiny.body.v3",
            env!("CARGO_PKG_VERSION"),
            BUILD_ID,
            DATA_MODEL_VERSION,
            TYPE_RULES_VERSION,
            NUMERIC_SEMANTICS_VERSION,
            &key.environment,
            &key.file,
            &key.source,
            &key.function,
            key.emit_ir,
            key.collect_facts,
        ))
        .expect("v3 body key serializable");
        digest_bytes(&bytes)[7..].to_owned()
    }

    fn load_v3_body(&self, key: &BodyKey) -> Option<CachedBodyV2> {
        let dir = self.directory.as_ref()?;
        let hash = Self::v3_body_key(key);
        let path = dir.join("v3").join("body").join(format!("{hash}.json"));
        let mut bytes = Vec::new();
        let file = File::open(&path).ok()?;
        file.take(MAX_ENTRY as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() > MAX_ENTRY {
            return None;
        }
        let entry: DiskBodyEntryV2 = serde_json::from_slice(&bytes).ok()?;
        let body_bytes = serde_json::to_vec(&entry.body).ok()?;
        let expected = digest_bytes(&serde_json::to_vec(&(&hash, &body_bytes)).ok()?);
        if entry.key != hash || entry.digest != expected {
            return None;
        }
        Some(entry.body)
    }

    fn store_v3_body(&self, key: &BodyKey, body: &CachedBodyV2) {
        let Some(dir) = &self.directory else {
            return;
        };
        let hash = Self::v3_body_key(key);
        let Ok(body_bytes) = serde_json::to_vec(body) else {
            return;
        };
        let Ok(digest_input) = serde_json::to_vec(&(&hash, &body_bytes)) else {
            return;
        };
        let entry = DiskBodyEntryV2 {
            key: hash.clone(),
            digest: digest_bytes(&digest_input),
            body: body.clone(),
        };
        let Ok(encoded) = serde_json::to_vec(&entry) else {
            return;
        };
        if encoded.len() > MAX_ENTRY {
            return;
        }
        let body_dir = dir.join("v3").join("body");
        if fs::create_dir_all(&body_dir).is_ok() {
            let _ = publish(&body_dir.join(format!("{hash}.json")), &encoded);
        }
    }

    pub(crate) fn enforce_v3_quota(&self) {
        let Some(dir) = &self.directory else {
            return;
        };
        trim_v3_disk(&dir.join("v3"), self.max_bytes);
    }
}

fn iface_record_digest(module_id: &str, source_digest: &str, interface_digest: &str) -> String {
    let bytes = serde_json::to_vec(&(module_id, source_digest, interface_digest))
        .expect("iface record fields serializable");
    digest_bytes(&bytes)
}

// --- trim_v3_disk_fn ---
fn trim_v3_disk(v3_root: &Path, max_bytes: u64) {
    let mut files = Vec::new();
    for sub in ["mod", "iface", "body", "lex", "lib"] {
        let dir = v3_root.join(sub);
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_file() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with('.') || name.ends_with(".tmp") {
                    continue;
                }
                let rel = format!("{sub}/{name}");
                files.push((meta.modified().ok(), rel, path, meta.len()));
            }
        }
    }
    let mut total: u64 = files.iter().map(|(_, _, _, sz)| *sz).sum();
    if total <= max_bytes {
        return;
    }
    let target = if max_bytes > 16 * 1024 {
        max_bytes * 9 / 10
    } else {
        max_bytes
    };
    files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    for (_, _, path, size) in files {
        if total <= target {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total = total.saturating_sub(size);
        }
    }
}

pub(crate) fn included_files_fresh(hashes: &BTreeMap<String, [u8; 32]>) -> bool {
    hashes.iter().all(|(path, expected)| {
        fs::read(path)
            .ok()
            .is_some_and(|bytes| utiny_base::hash::blake3_digest(&bytes) == *expected)
    })
}

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::{GO0_PROFILE, GO1_PROFILE, ProjectInput, is_v2_profile};
use utiny_core::source::{CapturedFile, Snapshot, digest_bytes};
use utiny_frontends::{BodyCache, BodyCacheV2, CachedBody, CachedBodyV2, LexCache, TokenSpans};

use crate::{BUILD_ID, artifact_io::publish};

const MAX_ENTRY: usize = 4 * 1024 * 1024;
const MAX_TOTAL: u64 = 64 * 1024 * 1024;
const MAX_BODIES_PER_SNAPSHOT: usize = 4096;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CacheMode {
    #[default]
    Default,
    Full,
}

#[derive(Debug, Default)]
pub(crate) struct Cache {
    entries: Mutex<BTreeMap<String, MemoryEntry>>,
    bodies: Mutex<Vec<BodyBaseline>>,
    bodies_v2: Mutex<Vec<BodyBaselineV2>>,
    pub(crate) directory: Option<PathBuf>,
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

#[derive(Default, Serialize)]
pub(crate) struct Reuse {
    hits: usize,
    misses: usize,
    files: Vec<FileReuse>,
    pub(crate) bodies: BodyReuse,
}

#[derive(Default, Serialize)]
pub(crate) struct BodyReuse {
    hits: usize,
    misses: usize,
    functions: Vec<FunctionReuse>,
}

#[derive(Serialize)]
struct FunctionReuse {
    file: String,
    function: String,
    stage: &'static str,
    reason: &'static str,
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
struct BodyBaseline {
    snapshot: String,
    generation: u64,
    entries: BTreeMap<BodyKey, Arc<CachedBody>>,
}

#[derive(Debug)]
struct BodyBaselineV2 {
    snapshot: String,
    generation: u64,
    entries: BTreeMap<BodyKey, Arc<CachedBodyV2>>,
}

pub(crate) struct BodyAccess<'a> {
    cache: &'a Cache,
    snapshot: &'a Snapshot,
    mode: CacheMode,
    generation: u64,
    environment: String,
    pending: BTreeMap<BodyKey, Arc<CachedBody>>,
    reuse: &'a mut BodyReuse,
}

pub(crate) struct BodyAccessV2<'a> {
    cache: &'a Cache,
    snapshot: &'a Snapshot,
    mode: CacheMode,
    generation: u64,
    environment: String,
    pending: BTreeMap<BodyKey, Arc<CachedBodyV2>>,
    reuse: &'a mut BodyReuse,
}

#[derive(Serialize)]
struct FileReuse {
    file: String,
    stage: &'static str,
    reason: &'static str,
}

pub(crate) struct CacheAccess<'a> {
    cache: &'a Cache,
    input: &'a ProjectInput,
    mode: CacheMode,
    generation: u64,
    pub(crate) reuse: Reuse,
}

impl<'a> CacheAccess<'a> {
    pub(crate) fn new(cache: &'a Cache, input: &'a ProjectInput, mode: CacheMode) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static GENERATION: AtomicU64 = AtomicU64::new(1);
        Self {
            cache,
            input,
            mode,
            generation: GENERATION.fetch_add(1, Ordering::Relaxed),
            reuse: Reuse::default(),
        }
    }

    pub(crate) fn with_bodies<T, E>(
        &mut self,
        snapshot: &Snapshot,
        analyze: impl FnOnce(&mut dyn LexCache, &mut dyn BodyCache) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut reuse = std::mem::take(&mut self.reuse.bodies);
        let mut bodies = BodyAccess {
            cache: self.cache,
            snapshot,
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

    pub(crate) fn with_bodies_v2<T, E>(
        &mut self,
        snapshot: &Snapshot,
        analyze: impl FnOnce(&mut dyn LexCache, &mut dyn BodyCacheV2) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut reuse = std::mem::take(&mut self.reuse.bodies);
        let mut bodies = BodyAccessV2 {
            cache: self.cache,
            snapshot,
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
        let bytes = if is_v2_profile(&self.input.manifest.language_profile) {
            serde_json::to_vec(&(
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
            .expect("v2 cache key fields are serializable")
        } else {
            serde_json::to_vec(&(
                "utiny.lex.v1",
                env!("CARGO_PKG_VERSION"),
                BUILD_ID,
                &self.input.manifest.language_profile,
                &self.input.manifest.target,
                &file.logical_path,
                &file.digest,
            ))
            .expect("cache key fields are serializable")
        };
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
        let allow_inserted = matches!(
            self.input.manifest.language_profile.as_str(),
            GO0_PROFILE | GO1_PROFILE
        );
        if entry.key != key
            || entry.digest != spans_digest(key, &entry.spans)
            || !valid_spans(source, &entry.spans, allow_inserted)
        {
            return Err("invalid_entry");
        }
        Ok(entry.spans)
    }
}

impl BodyAccess<'_> {
    fn key(&self, file: &str, function: &str, emit_ir: bool, collect_facts: bool) -> BodyKey {
        let files = &self.snapshot.files;
        let index = files
            .binary_search_by(|item| item.logical_path.as_str().cmp(file))
            .expect("function source is included in the captured snapshot");
        BodyKey {
            environment: self.environment.clone(),
            file: file.to_owned(),
            source: files[index].digest.clone(),
            function: function.to_owned(),
            emit_ir,
            collect_facts,
        }
    }

    fn remember(&mut self, key: BodyKey, body: Arc<CachedBody>) {
        if self.pending.len() < MAX_BODIES_PER_SNAPSHOT {
            self.pending.insert(key, body);
        }
    }

    fn commit(self) {
        if self.pending.is_empty() {
            return;
        }
        let Ok(mut baselines) = self.cache.bodies.lock() else {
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
            baselines.push(BodyBaseline {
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

impl BodyCache for BodyAccess<'_> {
    fn prepare(&mut self, declaration_environment: &[u8]) {
        if self.mode == CacheMode::Default {
            self.environment = digest_bytes(declaration_environment);
        }
    }

    fn load_body(
        &mut self,
        file: &str,
        function: &str,
        emit_ir: bool,
        collect_facts: bool,
    ) -> Option<CachedBody> {
        let body = if self.mode == CacheMode::Default {
            let key = self.key(file, function, emit_ir, collect_facts);
            let body = self.cache.bodies.lock().ok().and_then(|baselines| {
                baselines
                    .iter()
                    .find_map(|baseline| baseline.entries.get(&key).cloned())
            });
            if let Some(body) = &body {
                self.remember(key, Arc::clone(body));
            }
            body
        } else {
            None
        };
        self.reuse.hits += usize::from(body.is_some());
        self.reuse.misses += usize::from(body.is_none());
        self.reuse.functions.push(FunctionReuse {
            file: file.to_owned(),
            function: function.to_owned(),
            stage: if emit_ir { "lower" } else { "type_check" },
            reason: match (self.mode, body.is_some()) {
                (CacheMode::Full, _) => "forced_full",
                (_, true) => "session_hit",
                _ => "new_key",
            },
        });
        body.as_deref().cloned()
    }

    fn store_body(
        &mut self,
        file: &str,
        function: &str,
        emit_ir: bool,
        collect_facts: bool,
        body: CachedBody,
    ) {
        if self.mode == CacheMode::Default {
            self.remember(
                self.key(file, function, emit_ir, collect_facts),
                Arc::new(body),
            );
        }
    }
}

impl BodyAccessV2<'_> {
    fn key(&self, file: &str, function: &str, emit_ir: bool, collect_facts: bool) -> BodyKey {
        let files = &self.snapshot.files;
        let index = files
            .binary_search_by(|item| item.logical_path.as_str().cmp(file))
            .expect("function source is included in the captured snapshot");
        BodyKey {
            environment: self.environment.clone(),
            file: file.to_owned(),
            source: files[index].digest.clone(),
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

    fn load_body(
        &mut self,
        file: &str,
        function: &str,
        emit_ir: bool,
        collect_facts: bool,
    ) -> Option<CachedBodyV2> {
        let body = if self.mode == CacheMode::Default {
            let key = self.key(file, function, emit_ir, collect_facts);
            let body = self.cache.bodies_v2.lock().ok().and_then(|baselines| {
                baselines
                    .iter()
                    .find_map(|baseline| baseline.entries.get(&key).cloned())
            });
            if let Some(body) = &body {
                self.remember(key, Arc::clone(body));
            }
            body
        } else {
            None
        };
        self.reuse.hits += usize::from(body.is_some());
        self.reuse.misses += usize::from(body.is_none());
        self.reuse.functions.push(FunctionReuse {
            file: file.to_owned(),
            function: function.to_owned(),
            stage: if emit_ir { "lower" } else { "type_check" },
            reason: match (self.mode, body.is_some()) {
                (CacheMode::Full, _) => "forced_full",
                (_, true) => "session_hit",
                _ => "new_key",
            },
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
            self.remember(
                self.key(file, function, emit_ir, collect_facts),
                Arc::new(body),
            );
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

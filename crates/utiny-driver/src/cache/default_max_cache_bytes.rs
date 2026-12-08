use super::*;

pub const DEFAULT_MAX_CACHE_BYTES: u64 = 512 * 1024 * 1024;

pub(super) const MAX_ENTRY: usize = 32 * 1024 * 1024;

pub(super) const MAX_TOTAL: u64 = 64 * 1024 * 1024;

pub(super) const MAX_BODIES_PER_SNAPSHOT: usize = 1_000_000;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CacheMode {
    #[default]
    Default,
    Full,
}

#[derive(Debug)]
pub(crate) struct Cache {
    pub(super) entries: Mutex<BTreeMap<String, MemoryEntry>>,
    pub(super) bodies: Mutex<Vec<BodyBaseline>>,
    pub(super) bodies_v2: Mutex<Vec<BodyBaselineV2>>,
    pub(super) modules_v3: Mutex<BTreeMap<String, (VerifiedModuleIrV2, Vec<Diagnostic>)>>,
    pub(super) ifaces_v3: Mutex<BTreeMap<String, InterfaceRecord>>,
    pub(crate) directory: Option<PathBuf>,
    pub(crate) max_bytes: u64,
}

impl Default for Cache {
    fn default() -> Self {
        Self {
            entries: Mutex::new(BTreeMap::new()),
            bodies: Mutex::new(Vec::new()),
            bodies_v2: Mutex::new(Vec::new()),
            modules_v3: Mutex::new(BTreeMap::new()),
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
    pub(super) digest: String,
}

#[derive(Serialize, Deserialize)]
pub(super) struct DiskBodyEntryV2 {
    pub(super) key: String,
    pub(super) digest: String,
    pub(super) body: CachedBodyV2,
}

#[derive(Debug)]
pub(super) struct MemoryEntry {
    pub(super) generation: u64,
    pub(super) spans: Arc<TokenSpans>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct DiskEntry {
    pub(super) key: String,
    pub(super) digest: String,
    pub(super) spans: TokenSpans,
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
pub(super) struct BodyKey {
    pub(super) environment: String,
    pub(super) file: String,
    pub(super) source: String,
    pub(super) function: String,
    pub(super) emit_ir: bool,
    pub(super) collect_facts: bool,
}

#[derive(Debug)]
pub(super) struct BodyBaseline {
    pub(super) snapshot: String,
    pub(super) generation: u64,
    pub(super) entries: BTreeMap<BodyKey, Arc<CachedBody>>,
}

#[derive(Debug)]
pub(super) struct BodyBaselineV2 {
    pub(super) snapshot: String,
    pub(super) generation: u64,
    pub(super) entries: BTreeMap<BodyKey, Arc<CachedBodyV2>>,
}

pub(crate) struct BodyAccess<'a> {
    pub(super) cache: &'a Cache,
    pub(super) snapshot: &'a Snapshot,
    pub(super) mode: CacheMode,
    pub(super) generation: u64,
    pub(super) environment: String,
    pub(super) pending: BTreeMap<BodyKey, Arc<CachedBody>>,
    pub(super) reuse: &'a mut BodyReuse,
}

pub(crate) struct BodyAccessV2<'a> {
    pub(super) cache: &'a Cache,
    pub(super) snapshot: &'a Snapshot,
    pub(super) synthetic_digests: BTreeMap<String, String>,
    pub(super) mode: CacheMode,
    pub(super) generation: u64,
    pub(super) environment: String,
    pub(super) pending: BTreeMap<BodyKey, Arc<CachedBodyV2>>,
    pub(super) reuse: &'a mut BodyReuse,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileReuse {
    pub file: String,
    pub stage: &'static str,
    pub reason: &'static str,
}

pub(crate) struct CacheAccess<'a> {
    pub(super) cache: &'a Cache,
    pub(super) input: &'a ProjectInput,
    pub(super) mode: CacheMode,
    pub(super) generation: u64,
    pub(crate) jobs: usize,
    pub(crate) reuse: Reuse,
    pub(super) queries: Option<&'a crate::query_layers::QueryLayers>,
}

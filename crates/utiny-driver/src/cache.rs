use crate::workspace::ProjectInput;
use crate::{BUILD_ID, artifact_io::publish};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use utiny_base::diagnostic::Diagnostic;
use utiny_base::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_base::source::{CapturedFile, Snapshot, digest_bytes};
use utiny_frontends::profiles::builtin_descriptor;
use utiny_frontends::{BodyCacheV2, CachedBodyV2, LexCache, TokenSpans};
use utiny_ir::v2::{ModuleArtifact, VerifiedModuleIrV2};

mod body_access;
mod cache_access;
mod default_max_cache_bytes;
mod trim_disk_fn;
mod trim_v3_disk_fn;

use body_access::{memory_size, spans_digest, valid_spans};
pub(crate) use default_max_cache_bytes::{BodyAccessV2, Cache, CacheAccess, InterfaceRecord};
use default_max_cache_bytes::{
    BodyBaselineV2, BodyKey, DiskBodyEntryV2, DiskEntry, MAX_BODIES_PER_SNAPSHOT, MAX_ENTRY,
    MAX_TOTAL, MemoryEntry,
};
pub use default_max_cache_bytes::{
    BodyReuse, CacheMode, DEFAULT_MAX_CACHE_BYTES, FileReuse, FunctionReuse, ModuleReuse,
    ModuleReuseEntry, Reuse,
};
use trim_disk_fn::trim_disk;
use trim_v3_disk_fn::trim_v3_disk;

//! P4.2a: five-layer red-green query facade (ADR-018 pillar 6) over utiny-query.
//!
//! Layers: Signature, Body, Hir (verified IR v2 module), Lir (lowered SSA text),
//! Obj (object bytes). The driver pipeline publishes Signature, Body and Hir
//! per unit (P4.2c); Lir and Obj are produced inside the backend crate, so
//! they remain unwired here until the backend exposes them. Inputs are content
//! fingerprints: one per source file
//! (src:<path>), one per published layer cell (<kind>:<id>) and one stable
//! toolchain slot. Layer cells record the dep stamps observed at publish time;
//! a later lookup turns Stale as soon as any recorded dep input changed, and
//! it must also see every caller-asserted expected dep recorded with its
//! current fingerprint -- an under-recorded publish cannot stay green. Values
//! are shared as Arc so a fresh lookup hands out the memoized artifact without
//! cloning the payload.

use std::sync::{Arc, Mutex};
use utiny_core::numerics::{DATA_MODEL_VERSION, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION};
use utiny_core::project::ProjectInput;
use utiny_ir::v2::VerifiedModuleIrV2;
use utiny_query::{InputStamp, QueryDb, QueryKey, Verify, fingerprint_bytes, fingerprint_str};

use crate::BUILD_ID;

/// One of the five queryable compilation layers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryLayer {
    Signature,
    Body,
    Hir,
    Lir,
    Obj,
}

impl QueryLayer {
    /// Stable key prefix, also the query-input namespace of published cells.
    pub fn kind(self) -> &'static str {
        match self {
            QueryLayer::Signature => "signature",
            QueryLayer::Body => "body",
            QueryLayer::Hir => "hir",
            QueryLayer::Lir => "lir",
            QueryLayer::Obj => "obj",
        }
    }
}

/// Dependency edge of a layer cell: one source file, one upstream layer cell
/// of the same pipeline, or the toolchain identity. All toolchain deps resolve
/// to one stable input slot so a toolchain swap invalidates every cell at once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueryDep {
    Source(String),
    Layer(QueryLayer, String),
    Toolchain(String),
}

impl QueryDep {
    fn input_id(&self) -> String {
        match self {
            QueryDep::Source(path) => format!("src:{path}"),
            QueryDep::Layer(layer, id) => format!("{}:{id}", layer.kind()),
            QueryDep::Toolchain(_) => "toolchain".to_string(),
        }
    }
}

/// A memoized layer artifact.
#[derive(Debug, Clone)]
pub enum QueryValue {
    /// Verified IR v2 module (Hir layer); the producer pairs it with the
    /// content fingerprint of the module identity it derived it from.
    Hir {
        module: Box<VerifiedModuleIrV2>,
        content_fingerprint: u64,
    },
    /// Deterministic text artifact (Lir layer, signature tables).
    Text(String),
    /// Binary artifact (Obj layer).
    Bytes(Vec<u8>),
}

impl QueryValue {
    /// Content-addressed fingerprint; identical content keeps cells green.
    fn fingerprint(&self) -> u64 {
        match self {
            QueryValue::Hir {
                content_fingerprint,
                ..
            } => *content_fingerprint,
            QueryValue::Text(text) => fingerprint_str(text),
            QueryValue::Bytes(bytes) => fingerprint_bytes(bytes),
        }
    }
}

/// Outcome counters of a QueryLayers engine.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct QueryStats {
    pub computed: u64,
    pub reused: u64,
    pub stale: u64,
}

/// Result of checking one layer cell against the current input fingerprints.
#[derive(Debug, Clone)]
pub enum LayerState {
    /// Cell is green — reuse the memoized artifact.
    Reuse(Arc<QueryValue>),
    /// No cell or some recorded dep changed — recompute, then publish.
    Stale,
}

/// Red-green query engine for the five compilation layers.
pub struct QueryLayers {
    db: Mutex<QueryDb<Arc<QueryValue>>>,
    stats: Mutex<QueryStats>,
}

impl QueryLayers {
    pub fn new() -> Self {
        Self {
            db: Mutex::new(QueryDb::new()),
            stats: Mutex::new(QueryStats::default()),
        }
    }

    /// Registers (or updates) the content fingerprint of one source file.
    pub fn set_source(&self, path: &str, bytes: &[u8]) {
        self.db
            .lock()
            .expect("query db lock")
            .set_input(format!("src:{path}"), fingerprint_bytes(bytes));
    }

    /// Registers (or updates) the toolchain identity input.
    pub fn set_toolchain(&self, build_id: &str) {
        self.db
            .lock()
            .expect("query db lock")
            .set_input("toolchain", fingerprint_str(build_id));
    }

    /// Checks one layer cell against the caller-asserted expected deps; green
    /// cells count as reused, the rest as stale. Every expected dep must be
    /// registered and recorded on the cell with its current fingerprint, so a
    /// publish that under-reports its deps cannot stay green.
    pub fn lookup(&self, layer: QueryLayer, id: &str, expected: &[QueryDep]) -> LayerState {
        let key = QueryKey::new(layer.kind(), id);
        let green = {
            let db = self.db.lock().expect("query db lock");
            let expected_stamps: Option<Vec<(String, u64)>> = expected
                .iter()
                .map(|dep| {
                    let input_id = dep.input_id();
                    db.input_fingerprint(&input_id)
                        .map(|fingerprint| (input_id, fingerprint))
                })
                .collect();
            match expected_stamps {
                Some(stamps) => match db.verify_with_expected(&key, &stamps) {
                    Verify::Green(value) => Some(Arc::clone(value)),
                    Verify::Red => None,
                },
                None => None,
            }
        };
        let mut stats = self.stats.lock().expect("query stats lock");
        match green {
            Some(value) => {
                stats.reused += 1;
                LayerState::Reuse(value)
            }
            None => {
                stats.stale += 1;
                LayerState::Stale
            }
        }
    }

    /// Publishes a recomputed artifact and its observed dep stamps. Dep inputs
    /// not registered yet are pre-registered with the sentinel fingerprint 0
    /// (FNV fingerprints are never 0), so the cell stays green until that
    /// input first appears, then invalidates.
    pub fn publish(&self, layer: QueryLayer, id: &str, value: QueryValue, deps: &[QueryDep]) {
        let fingerprint = value.fingerprint();
        let key = QueryKey::new(layer.kind(), id);
        let stamps = {
            let mut db = self.db.lock().expect("query db lock");
            db.set_input(format!("{}:{id}", layer.kind()), fingerprint);
            deps.iter()
                .map(|dep| {
                    let input_id = dep.input_id();
                    if db.input_fingerprint(&input_id).is_none() {
                        db.set_input(input_id.clone(), 0);
                    }
                    InputStamp::new(
                        input_id.clone(),
                        db.input_fingerprint(&input_id).unwrap_or(0),
                    )
                })
                .collect::<Vec<_>>()
        };
        self.db
            .lock()
            .expect("query db lock")
            .insert(key, Arc::new(value), stamps);
        self.stats.lock().expect("query stats lock").computed += 1;
    }

    /// Drops one memoized cell; the next lookup is stale. Returns true when a
    /// cell existed.
    pub fn evict_layer(&self, layer: QueryLayer, id: &str) -> bool {
        let key = QueryKey::new(layer.kind(), id);
        self.db.lock().expect("query db lock").evict(&key).is_some()
    }

    pub fn stats(&self) -> QueryStats {
        *self.stats.lock().expect("query stats lock")
    }
}

impl Default for QueryLayers {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for QueryLayers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QueryLayers")
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

/// Stable identity of the compilation toolchain for query invalidation:
/// package version, build id, the semantic version constants and the
/// profile/target pair. Any change stales every layer cell at once.
pub(crate) fn query_toolchain_id(input: &ProjectInput) -> String {
    format!(
        "{}|{}|{DATA_MODEL_VERSION}|{TYPE_RULES_VERSION}|{NUMERIC_SEMANTICS_VERSION}|{}|{}",
        env!("CARGO_PKG_VERSION"),
        BUILD_ID,
        input.manifest.language_profile,
        input.manifest.target,
    )
}

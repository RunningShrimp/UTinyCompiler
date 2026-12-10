//! Shared provenance state for the temporal heap-lifecycle replay.
//!
//! `BlockState` joins definite-only: locals and per-site facts survive a
//! merge only when every predecessor agrees, while escape marks accumulate
//! because any single escape path already disqualifies a leak report.

use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BlockState {
    pub(super) locals: Vec<Option<u32>>,
    pub(super) freed: BTreeSet<u32>,
    pub(super) initialized: BTreeSet<u32>,
    /// Sites whose allocation provably left the function on some path
    /// (returned, passed to a callee, stored through an unknown pointer or
    /// into an escaped allocation). A site is only reported as a leak when no
    /// path escaped it, so this set joins by union semantics while the merge
    /// keeps the definite-only intersection used by the other facts.
    pub(super) escaped: BTreeSet<u32>,
    /// Parameter origins (see `param_site`) dereferenced on every path
    /// reaching this block. Feeds the interprocedural null-dereference
    /// summary: only parameters that a callee dereferences unconditionally
    /// reject proven-null arguments at call sites.
    pub(super) deref_params: BTreeSet<u32>,
    /// Definite content of heap allocations keyed by allocation site: a site
    /// maps to an origin only when every store into it (on every path) wrote
    /// the same origin, so a load through the site can recover that origin
    /// (T30 heap-alias null value flow; anything else stays unknown).
    pub(super) site_content: BTreeMap<u32, u32>,
}

impl BlockState {
    /// Definite-only join: locals keep an origin only when both paths agree;
    /// a site stays freed or initialized only when every predecessor agrees;
    /// escape marks accumulate (any escape path disqualifies a leak report);
    /// site content survives only when every path stored the same origin.
    pub(super) fn merge(&self, incoming: &BlockState) -> BlockState {
        let locals = self
            .locals
            .iter()
            .zip(incoming.locals.iter())
            .map(|(a, b)| if a == b { *a } else { None })
            .collect();
        let freed = self.freed.intersection(&incoming.freed).copied().collect();
        let initialized = self
            .initialized
            .intersection(&incoming.initialized)
            .copied()
            .collect();
        let mut escaped = self.escaped.clone();
        escaped.extend(incoming.escaped.iter().copied());
        let deref_params = self
            .deref_params
            .intersection(&incoming.deref_params)
            .copied()
            .collect();
        let mut site_content = BTreeMap::new();
        for (site, origin) in &self.site_content {
            if incoming.site_content.get(site) == Some(origin) {
                site_content.insert(*site, *origin);
            }
        }
        BlockState {
            locals,
            freed,
            initialized,
            escaped,
            deref_params,
            site_content,
        }
    }
}

/// Whether an extern import produces heap memory that participates in the
/// temporal lifecycle (same family table as the ownership pass).
pub(super) fn allocation_site(symbol: &str) -> bool {
    match symbol {
        "malloc" | "calloc" | "realloc" | "aligned_alloc" | "strdup" => true,
        s if s.starts_with("utiny_rt_") && (s.contains("alloc") || s.contains("new")) => true,
        s if s.starts_with("utiny_alloc") => true,
        _ => false,
    }
}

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
    /// Heap cells that provably stash a parameter pointer: a site maps to
    /// a parameter index only when every store into it (on every path)
    /// wrote that same parameter, so a load through the cell recovers the
    /// parameter origin and a later release still attributes to it (deep
    /// heap value flow).
    pub(super) heap_param_cells: BTreeMap<u32, usize>,
    /// Per-parameter maximum constant byte offset seen in pointer
    /// arithmetic on that parameter, kept only when every path reaching this
    /// block performs it (definite intersection). Feeds the interprocedural
    /// out-of-bounds summary at call sites.
    pub(super) param_reach: BTreeMap<usize, i64>,
    /// Static byte length of constant-count heap allocations keyed by site
    /// (HeapAllocAt with count_on_stack == false allocates exactly one
    /// element). Enables the const-offset out-of-bounds check on PtrAddAt.
    pub(super) alloc_len: BTreeMap<u32, u64>,
    /// Parameter indices whose pointee (the value obtained by dereferencing
    /// the parameter) is released through `HeapFreeAt` on every path of the
    /// function. Feeds the interprocedural alias-free summary: a call site
    /// can then mark the caller-side pointee allocation as released.
    pub(super) pointee_free_of: BTreeSet<usize>,
    /// Parameter indices whose cell was written through on some path
    /// (union semantics, unlike the definite facts above). Feeds the
    /// interprocedural invalidation summary (T34): a call site clears the
    /// caller-side content/stash records of arguments whose callee
    /// overwrote the cell, so stale origins cannot resurrect.
    pub(super) cell_writes: BTreeSet<usize>,
    /// The most recent pointer origin dereferenced by `LoadPtrAt`, or None.
    /// A one-value window mirroring `last_const`: lowering always places
    /// `HeapFreeAt` right after the load whose result it releases.
    pub(super) last_loaded_from: Option<u32>,
    /// The most recent constant pushed on the operand stack (ConstInt), or
    /// None. This is a deliberately narrow one-value window: pointer
    /// arithmetic lowering always places ConstInt immediately before
    /// PtrAddAt, and any other stack-consuming instruction invalidates it.
    pub(super) last_const: Option<i64>,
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
        let mut heap_param_cells = BTreeMap::new();
        for (site, param) in &self.heap_param_cells {
            if incoming.heap_param_cells.get(site) == Some(param) {
                heap_param_cells.insert(*site, *param);
            }
        }
        BlockState {
            locals,
            freed,
            initialized,
            escaped,
            deref_params,
            site_content,
            heap_param_cells,
            alloc_len: {
                let mut joined = self.alloc_len.clone();
                joined.extend(incoming.alloc_len.iter().map(|(k, v)| (*k, *v)));
                joined
            },
            param_reach: {
                let mut joined = BTreeMap::new();
                for (k, mine) in &self.param_reach {
                    if let Some(theirs) = incoming.param_reach.get(k) {
                        joined.insert(*k, (*mine).min(*theirs));
                    }
                }
                joined
            },
            last_const: None,
            last_loaded_from: None,
            pointee_free_of: self
                .pointee_free_of
                .intersection(&incoming.pointee_free_of)
                .copied()
                .collect(),
            cell_writes: {
                let mut joined = self.cell_writes.clone();
                joined.extend(incoming.cell_writes.iter().copied());
                joined
            },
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

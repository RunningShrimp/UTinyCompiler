//! Heap-mediated parameter value flow (stash cells).
//!
//! Storing a parameter origin into a definite heap cell keeps the
//! (site, parameter) pair; loading through that site recovers the
//! parameter origin so a later release still attributes to the parameter
//! (deep heap value flow). Definite-only: a cell keeps its stash only
//! while every path stores the same parameter.

use super::origins::{NULL_ORIGIN, is_param_origin, param_index, param_site};
use super::state::BlockState;

/// Definite-only store bookkeeping: a non-parameter value keeps the plain
/// content record and clears any stash; a parameter value stashes the
/// (site, parameter) pair; an unknown store clears both.
pub(super) fn record_store(state: &mut BlockState, base: u32, stored: Option<u32>) {
    // T34: any store through the callee's own cell parameter marks the
    // write so the call site can invalidate the caller-side record for
    // that argument (union semantics: the summary collects the mark from
    // every reachable Return path).
    if is_param_origin(base) {
        state.cell_writes.insert(param_index(base));
    }
    match stored {
        Some(value) if !is_param_origin(value) || value == NULL_ORIGIN => {
            state.site_content.insert(base, value);
            state.heap_param_cells.remove(&base);
        }
        Some(value) => {
            state.heap_param_cells.insert(base, param_index(value));
            state.site_content.remove(&base);
        }
        None => {
            state.site_content.remove(&base);
            state.heap_param_cells.remove(&base);
        }
    }
}

/// The origin a load through `site` produces: the definite stored origin,
/// else a stashed parameter origin, else unknown.
pub(super) fn read_through(state: &BlockState, site: u32) -> Option<u32> {
    state
        .site_content
        .get(&site)
        .copied()
        .or_else(|| state.heap_param_cells.get(&site).map(|&k| param_site(k)))
}

/// Attribute a release whose operand was unknown but whose producer was a
/// direct parameter dereference (`*k` loaded then freed).
pub(super) fn release_via_last_load(state: &mut BlockState) {
    if let Some(base) = state.last_loaded_from.take() {
        if is_param_origin(base) {
            state.pointee_free_of.insert(param_index(base));
        }
    }
}

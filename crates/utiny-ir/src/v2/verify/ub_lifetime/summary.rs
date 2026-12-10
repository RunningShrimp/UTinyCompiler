//! Per-function heap-lifecycle machinery (fixpoint, summary, reporting).
//!
//! Parameters enter a function as synthetic tracked origins (see
//! param_site), so a callee that releases a parameter produces a
//! per-function free summary. The summary lists the parameter indexes that
//! are definitely freed on every path: it is the intersection of the freed
//! sets over all reachable Return blocks, restricted to parameter origins.
//! Findings inside the callee are raised by the normal two-phase replay;
//! the summary only transports the effect to callers.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use utiny_core::diagnostic::DiagnosticResult;

use super::super::block::{StackDelta, verify_block_with_trace};
use super::super::function::collect_locals;
use super::super::helpers::successors;
use super::origins::{NULL_ORIGIN, param_site};
use super::state::BlockState;
use super::state::allocation_site;
use super::trace::apply_instruction;

use crate::v2::inst::*;
use crate::v2::module::ModuleIrV2;
use crate::v2::types::*;

pub(super) struct Prepared {
    pub(super) locals: Vec<Option<TypeId>>,
    pub(super) traces: Vec<Vec<StackDelta>>,
    pub(super) site_ids: Vec<Vec<u32>>,
    pub(super) seeded: BTreeSet<u32>,
}

pub(super) fn prepare(
    module: &ModuleIrV2,
    import_sigs: &[(Vec<TypeId>, Vec<TypeId>)],
    func: &FunctionIrV2,
) -> DiagnosticResult<Prepared> {
    let table = &module.local_type_table;
    let locals = collect_locals(func, table)?;
    let mut traces: Vec<Vec<StackDelta>> = Vec::with_capacity(func.blocks.len());
    for block in &func.blocks {
        let (_effects, trace) = verify_block_with_trace(
            block,
            func,
            &locals,
            table,
            &module.functions,
            &module.itables,
            Some(import_sigs),
        )
        .map_err(|mut diag| {
            diag.note.push(format!(
                "while tracing the heap lifecycle of function {:?}",
                func.name
            ));
            diag
        })?;
        traces.push(trace);
    }
    let (site_ids, seeded) = allocation_sites(module, func);
    Ok(Prepared {
        locals,
        traces,
        site_ids,
        seeded,
    })
}

pub(super) fn fixpoint(
    module: &ModuleIrV2,
    import_sigs: &[(Vec<TypeId>, Vec<TypeId>)],
    summaries: &[FuncSummary],
    func: &FunctionIrV2,
    prepared: &Prepared,
) -> DiagnosticResult<Vec<Option<BlockState>>> {
    let mut states: Vec<Option<BlockState>> = vec![None; func.blocks.len()];
    if func.entry >= func.blocks.len() {
        return Ok(states);
    }
    let param_count = func.params.len().min(prepared.locals.len());
    let mut entry_locals = vec![None; prepared.locals.len()];
    let mut entry_initialized = prepared.seeded.clone();
    for (k, entry_local) in entry_locals.iter_mut().enumerate().take(param_count) {
        let site = param_site(k);
        *entry_local = Some(site);
        entry_initialized.insert(site);
    }
    states[func.entry] = Some(BlockState {
        deref_params: BTreeSet::new(),
        site_content: BTreeMap::new(),
        locals: entry_locals,
        freed: BTreeSet::new(),
        initialized: entry_initialized,
        escaped: BTreeSet::new(),
        alloc_len: BTreeMap::new(),
        last_const: None,
    });
    let mut queue: VecDeque<usize> = VecDeque::new();
    queue.push_back(func.entry);
    let budget = func
        .blocks
        .len()
        .saturating_mul(prepared.locals.len().max(1))
        .saturating_mul(4)
        .saturating_add(16);
    let mut updates = 0usize;
    while let Some(bidx) = queue.pop_front() {
        if updates > budget {
            break;
        }
        let Some(state_in) = states[bidx].clone() else {
            continue;
        };
        let block = &func.blocks[bidx];
        let mut state = state_in;
        let mut stack: Vec<Option<u32>> = Vec::new();
        for (iidx, (inst, delta)) in block
            .instructions
            .iter()
            .zip(prepared.traces[bidx].iter())
            .enumerate()
        {
            apply_instruction(
                inst,
                *delta,
                module,
                import_sigs,
                summaries,
                func,
                &mut state,
                &mut stack,
                prepared.site_ids[bidx][iidx],
                false,
                &module.local_type_table,
            )?;
        }
        if matches!(block.terminator, TerminatorV2::Return { .. }) {
            // Everything still on the operand stack at a Return leaves the
            // function, so those origins escape to the caller.
            for known in stack.iter().flatten() {
                state.escaped.insert(*known);
            }
        }
        for succ in successors(block.terminator) {
            if succ >= states.len() {
                continue;
            }
            let merged = match &states[succ] {
                Some(existing) => existing.merge(&state),
                None => state.clone(),
            };
            if states[succ].as_ref() != Some(&merged) {
                states[succ] = Some(merged);
                queue.push_back(succ);
                updates += 1;
            }
        }
    }
    Ok(states)
}

/// Parameters definitely freed on every path: the intersection of the freed
/// sets over all reachable Return blocks, restricted to parameter origins.
/// The fixpoint stores per-block INPUT states, so each Return block is
/// replayed locally to recover its OUTPUT freed set before intersecting.
///
/// The summary also carries `deref`: parameter indexes dereferenced on every
/// path. Callers use it to reject proven-null constants passed into the
/// callee (see `trace::NULL_ORIGIN`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct FuncSummary {
    pub(super) freed: BTreeSet<usize>,
    pub(super) deref: BTreeSet<usize>,
    /// True when the function has exactly one result and every reachable
    /// Return path returns the proven-null constant. Callers then treat the
    /// call's result as provably null (see `trace::NULL_ORIGIN`).
    pub(super) returns_null: bool,
}

pub(super) fn summarize(
    module: &ModuleIrV2,
    import_sigs: &[(Vec<TypeId>, Vec<TypeId>)],
    summaries: &[FuncSummary],
    func: &FunctionIrV2,
    prepared: &Prepared,
    states: &[Option<BlockState>],
) -> DiagnosticResult<FuncSummary> {
    let mut freed_candidates: Vec<BTreeSet<u32>> = Vec::new();
    let mut deref_candidates: Vec<BTreeSet<u32>> = Vec::new();
    let mut return_tops: Vec<Option<u32>> = Vec::new();
    for (bidx, state) in states.iter().enumerate() {
        if !matches!(&func.blocks[bidx].terminator, TerminatorV2::Return { .. }) {
            continue;
        }
        let Some(state) = state else {
            continue;
        };
        let mut replay = state.clone();
        let mut stack: Vec<Option<u32>> = Vec::new();
        for (iidx, (inst, delta)) in func.blocks[bidx]
            .instructions
            .iter()
            .zip(prepared.traces[bidx].iter())
            .enumerate()
        {
            apply_instruction(
                inst,
                *delta,
                module,
                import_sigs,
                summaries,
                func,
                &mut replay,
                &mut stack,
                prepared.site_ids[bidx][iidx],
                false,
                &module.local_type_table,
            )?;
        }
        freed_candidates.push(replay.freed);
        deref_candidates.push(replay.deref_params);
        return_tops.push(stack.last().copied().flatten());
    }
    let mut freed = BTreeSet::new();
    let mut deref = BTreeSet::new();
    if freed_candidates.is_empty() {
        return Ok(FuncSummary {
            freed,
            deref,
            returns_null: false,
        });
    }
    for k in 0..func.params.len() {
        let site = param_site(k);
        if freed_candidates.iter().all(|freed| freed.contains(&site)) {
            freed.insert(k);
        }
        if deref_candidates.iter().all(|deref| deref.contains(&site)) {
            deref.insert(k);
        }
    }
    // A single-result function returns proven null only when every reachable
    // Return block ends with the null constant on top of the result stack.
    let returns_null = func.results.len() == 1
        && !deref_candidates.is_empty()
        && freed_candidates.len() == deref_candidates.len()
        && return_tops.iter().all(|top| *top == Some(NULL_ORIGIN));
    Ok(FuncSummary {
        freed,
        deref,
        returns_null,
    })
}

/// Deterministic site numbering: one ordinal per heap-producing instruction
/// in (block, instruction) order, stable across worklist replays and loop
/// re-entries.
fn allocation_sites(module: &ModuleIrV2, func: &FunctionIrV2) -> (Vec<Vec<u32>>, BTreeSet<u32>) {
    let mut site_ids = Vec::with_capacity(func.blocks.len());
    let mut seeded = BTreeSet::new();
    let mut next_site = 0u32;
    for block in &func.blocks {
        let mut sites = Vec::with_capacity(block.instructions.len());
        for inst in &block.instructions {
            let produces = match inst {
                InstructionV2::HeapAllocAt { .. } => true,
                InstructionV2::CallExtern { import_idx } => module
                    .imports
                    .get(*import_idx)
                    .map(|i| allocation_site(&i.symbol))
                    .unwrap_or(false),
                _ => false,
            };
            if produces {
                // calloc zero-fills, so its sites start out initialized.
                if let InstructionV2::CallExtern { import_idx } = inst {
                    if module
                        .imports
                        .get(*import_idx)
                        .map(|i| i.symbol == "calloc")
                        .unwrap_or(false)
                    {
                        seeded.insert(next_site);
                    }
                }
                sites.push(next_site);
                next_site += 1;
            } else {
                sites.push(u32::MAX);
            }
        }
        site_ids.push(sites);
    }
    (site_ids, seeded)
}

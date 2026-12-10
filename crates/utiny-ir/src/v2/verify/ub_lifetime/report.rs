//! Phase-2 reporting for the temporal heap-lifecycle pass.
//!
//! Replays every block against the converged input states with reporting
//! enabled, raises UAF / double-free / uninitialized-read findings at the
//! offending instruction, and reports definite heap leaks (E-UB-LEAK) for
//! sites that every reachable Return provably neither released nor let
//! escape.

use std::collections::BTreeSet;

use utiny_core::diagnostic::DiagnosticResult;

use super::errors::leaked_allocation;
use super::origins::param_site;
use super::summary::{Prepared, fixpoint};
use super::trace::apply_instruction;

use super::summary::FuncSummary;
use crate::v2::inst::*;
use crate::v2::module::ModuleIrV2;
use crate::v2::types::*;

/// Phase 2 for one function: replay every block against the converged input
/// states with reporting enabled, so a fact drained by a later merge never
/// becomes a finding.
pub(super) fn report_function(
    module: &ModuleIrV2,
    import_sigs: &[(Vec<TypeId>, Vec<TypeId>)],
    summaries: &[FuncSummary],
    func: &FunctionIrV2,
    prepared: &Prepared,
) -> DiagnosticResult<()> {
    let states = fixpoint(module, import_sigs, summaries, func, prepared)?;
    // Memory-leak facts: an allocation site allocated in this function is a
    // leak only when every reachable Return block provably neither released
    // it nor let it escape. Escape marks use any-path (union) semantics, so a
    // single escaping path disqualifies the report; freed uses all-path
    // (intersection via merge) semantics.
    let mut escaped_any: BTreeSet<u32> = BTreeSet::new();
    let mut freed_all: Option<BTreeSet<u32>> = None;
    let mut return_blocks: Vec<usize> = Vec::new();
    for (bidx, state_in) in states.iter().enumerate() {
        let Some(state) = state_in.clone() else {
            continue;
        };
        let mut replay = state;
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
                true,
                &module.local_type_table,
            )?;
        }
        if !matches!(&func.blocks[bidx].terminator, TerminatorV2::Return { .. }) {
            continue;
        }
        for known in stack.iter().flatten() {
            replay.escaped.insert(*known);
        }
        escaped_any.extend(replay.escaped.iter().copied());
        freed_all = Some(match freed_all {
            Some(existing) => existing.intersection(&replay.freed).copied().collect(),
            None => replay.freed,
        });
        return_blocks.push(bidx);
    }
    if return_blocks.is_empty() {
        return Ok(());
    }
    let freed_all = freed_all.unwrap_or_default();
    for (bidx, sites) in prepared.site_ids.iter().enumerate() {
        for (iidx, site) in sites.iter().enumerate() {
            if *site == u32::MAX || *site >= param_site(0) {
                continue;
            }
            if escaped_any.contains(site) || freed_all.contains(site) {
                continue;
            }
            let span = allocation_span(module, func, bidx, iidx);
            return Err(leaked_allocation(func, *site, span.as_ref()));
        }
    }
    Ok(())
}

/// The source span of the heap-producing instruction at (block, instruction)
/// index, used to anchor leak findings at the allocation site.
fn allocation_span(
    module: &ModuleIrV2,
    func: &FunctionIrV2,
    bidx: usize,
    iidx: usize,
) -> Option<utiny_core::diagnostic::SourceSpan> {
    match func.blocks.get(bidx)?.instructions.get(iidx)? {
        InstructionV2::HeapAllocAt { source, .. } => Some(source.clone()),
        InstructionV2::CallExtern { import_idx } => {
            module.imports.get(*import_idx).map(|i| i.source.clone())
        }
        _ => None,
    }
}

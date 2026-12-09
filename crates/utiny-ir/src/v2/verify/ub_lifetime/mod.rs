//! Temporal heap-lifecycle checks for module IR v2 (check --miri surface).
//!
//! ADR-018 Phase 5: utiny check --miri traces heap allocations through their
//! whole lifecycle. The analysis is deliberately definite-only: a site joins
//! the freed set when every path to a block has released it, and joins the
//! initialized set only when every path stored through it (or it came from a
//! zero-filling allocator). Findings are raised in a second pass against the
//! converged per-block states, so later merges can retract a fact before it
//! is ever reported. Unknown provenance never produces a finding, so real
//! frontend programs cannot trigger false positives. Unlike the ownership
//! pass, every function in the module is inspected: temporal safety is not
//! tied to the export surface.

use std::collections::{BTreeSet, VecDeque};

use utiny_core::diagnostic::DiagnosticResult;

mod errors;
mod trace;

use trace::{BlockState, allocation_site, apply_instruction};

use super::block::{StackDelta, verify_block_with_trace};
use super::function::collect_locals;
use super::helpers::successors;
use crate::v2::inst::*;
use crate::v2::module::{ModuleIrV2, VerifiedModuleIrV2};
use crate::v2::types::*;

pub fn check_module_undefined_behavior(module: &VerifiedModuleIrV2) -> DiagnosticResult<()> {
    let module = module.module();
    let import_sigs: Vec<(Vec<TypeId>, Vec<TypeId>)> = module
        .imports
        .iter()
        .map(|i| (i.params.clone(), i.results.clone()))
        .collect();
    for func in &module.functions {
        check_function(module, &import_sigs, func)?;
    }
    Ok(())
}

fn check_function(
    module: &ModuleIrV2,
    import_sigs: &[(Vec<TypeId>, Vec<TypeId>)],
    func: &FunctionIrV2,
) -> DiagnosticResult<()> {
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
    if func.entry >= func.blocks.len() {
        return Ok(());
    }
    let (site_ids, seeded) = allocation_sites(module, func);
    let mut states: Vec<Option<BlockState>> = vec![None; func.blocks.len()];
    states[func.entry] = Some(BlockState {
        locals: vec![None; locals.len()],
        freed: BTreeSet::new(),
        initialized: seeded.clone(),
    });
    let mut queue: VecDeque<usize> = VecDeque::new();
    queue.push_back(func.entry);
    let budget = func
        .blocks
        .len()
        .saturating_mul(locals.len().max(1))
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
            .zip(traces[bidx].iter())
            .enumerate()
        {
            apply_instruction(
                inst,
                *delta,
                module,
                import_sigs,
                func,
                &mut state,
                &mut stack,
                site_ids[bidx][iidx],
                false,
            )?;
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
    // Phase 2: report findings against the converged per-block input states,
    // so a block whose facts were drained by a later merge stays silent.
    for bidx in 0..func.blocks.len() {
        let Some(state) = states[bidx].clone() else {
            continue;
        };
        let mut replay = state;
        let mut stack: Vec<Option<u32>> = Vec::new();
        for (iidx, (inst, delta)) in func.blocks[bidx]
            .instructions
            .iter()
            .zip(traces[bidx].iter())
            .enumerate()
        {
            apply_instruction(
                inst,
                *delta,
                module,
                import_sigs,
                func,
                &mut replay,
                &mut stack,
                site_ids[bidx][iidx],
                true,
            )?;
        }
    }
    Ok(())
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

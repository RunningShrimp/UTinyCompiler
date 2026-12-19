//! ABI lifetime and allocator-ownership checks for public module exports.
//!
//! ABI-BOUND-06: a public export must not return a pointer into stack storage
//! created by the same call, because that storage dies when the function
//! returns. ABI-BOUND-09: allocation and release must stay inside one
//! allocator family; statically visible mixing is rejected before codegen.
//!
//! The analysis replays verified blocks over a small provenance model: every
//! stack value and every local slot is Option<Origin>, where None means
//! unknown storage, Stack is a StackAllocAt slot, UtinyHeap is utiny runtime
//! memory and Malloc is memory from the C allocator. Unknown is contagious:
//! block merges keep an origin only when both predecessors agree.
//!
//! Only public, non-hidden exports are inspected. Internal functions and
//! compiler helpers stay utiny-to-utiny and are governed by other passes.

use std::collections::VecDeque;

use utiny_core::diagnostic::DiagnosticResult;

mod errors;
mod trace;

use errors::lifetime_error;
use trace::apply_instruction;

use super::block::{StackDelta, verify_block_with_trace};
use super::function::collect_locals;
use super::helpers::successors;
use crate::v2::inst::*;
use crate::v2::module::{ExportFunc, ModuleIrV2};
use crate::v2::types::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Stack,
    UtinyHeap,
    Malloc,
}

pub(crate) fn check_module_abi_lifetimes(
    module: &ModuleIrV2,
    import_sigs: &[(Vec<TypeId>, Vec<TypeId>)],
) -> DiagnosticResult<()> {
    for exp in &module.exports {
        if !exp.is_public || exp.is_hidden {
            continue;
        }
        let Some(func) = module.functions.get(exp.local_fn_idx) else {
            continue;
        };
        check_export_function(module, import_sigs, exp, func)?;
    }
    Ok(())
}

fn check_export_function(
    module: &ModuleIrV2,
    import_sigs: &[(Vec<TypeId>, Vec<TypeId>)],
    exp: &ExportFunc,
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
                "while checking the ABI lifetime of export {:?}",
                exp.symbol
            ));
            diag
        })?;
        traces.push(trace);
    }
    if func.entry >= func.blocks.len() {
        return Ok(());
    }
    let mut states: Vec<Option<Vec<Option<Origin>>>> = vec![None; func.blocks.len()];
    states[func.entry] = Some(vec![None; locals.len()]);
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
        let mut local_origins = state_in;
        let mut stack: Vec<Option<Origin>> = Vec::new();
        for (inst, delta) in block.instructions.iter().zip(traces[bidx].iter()) {
            apply_instruction(
                inst,
                *delta,
                &mut stack,
                &mut local_origins,
                module,
                import_sigs,
                exp,
                func,
            )?;
        }
        if let TerminatorV2::Return { count } = &block.terminator {
            let base = stack.len().saturating_sub(*count);
            for (offset, origin) in stack[base..].iter().enumerate() {
                if *origin == Some(Origin::Stack) {
                    return Err(lifetime_error(exp, func, offset));
                }
            }
        }
        for succ in successors(&block.terminator) {
            if succ >= states.len() {
                continue;
            }
            let merged = match &states[succ] {
                Some(existing) => merge_states(existing, &local_origins),
                None => local_origins.clone(),
            };
            if states[succ].as_ref() != Some(&merged) {
                states[succ] = Some(merged);
                queue.push_back(succ);
                updates += 1;
            }
        }
    }
    Ok(())
}

fn merge_states(existing: &[Option<Origin>], incoming: &[Option<Origin>]) -> Vec<Option<Origin>> {
    existing
        .iter()
        .zip(incoming.iter())
        .map(|(a, b)| if a == b { *a } else { None })
        .collect()
}

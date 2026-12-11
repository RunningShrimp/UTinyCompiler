//! Bounded forward worklist data-flow analysis over the CFG.

use crate::v2::analysis::cfg::ControlFlowGraph;
use crate::v2::inst::{BlockIrV2, FunctionIrV2};

/// Runs a forward data-flow fixpoint over every reachable block.
///
/// * `entry_state` seeds the entry block; `other_state` seeds every other
///   block before predecessors are met into it.
/// * `transfer(block_idx, block, state)` applies one block's effect.
/// * `meet(acc, incoming)` merges one predecessor's out-state.
///
/// The lattice contract is the caller's responsibility: propagation stops
/// once no out-state changes, with a `2n+8` round cap so a non-monotone
/// transfer still terminates. Unreachable blocks keep their initial state.
pub fn forward_fixpoint<L: Clone + PartialEq>(
    func: &FunctionIrV2,
    cfg: &ControlFlowGraph,
    entry_state: L,
    other_state: L,
    mut transfer: impl FnMut(usize, &BlockIrV2, &mut L),
    meet: impl Fn(&mut L, &L),
) -> Vec<L> {
    let count = func.blocks.len();
    let fallback = other_state.clone();
    let mut outs: Vec<Option<L>> = vec![None; count];
    if count == 0 {
        return outs.into_iter().map(|_| fallback.clone()).collect();
    }
    let mut worklist = vec![cfg.entry];
    let mut rounds = 0usize;
    let cap = count * 2 + 8;
    while let Some(idx) = worklist.pop() {
        if !cfg.reachable[idx] {
            continue;
        }
        let mut state = if idx == cfg.entry {
            entry_state.clone()
        } else {
            other_state.clone()
        };
        for &pred in &cfg.predecessors[idx] {
            if let Some(out) = &outs[pred] {
                meet(&mut state, out);
            }
        }
        transfer(idx, &func.blocks[idx], &mut state);
        let changed = outs[idx].as_ref() != Some(&state);
        outs[idx] = Some(state);
        if changed {
            rounds += 1;
            if rounds > cap {
                break;
            }
            for &target in cfg.successors[idx].iter().rev() {
                if cfg.reachable[target] {
                    worklist.push(target);
                }
            }
        }
    }
    outs.into_iter()
        .map(|slot| slot.unwrap_or_else(|| fallback.clone()))
        .collect()
}

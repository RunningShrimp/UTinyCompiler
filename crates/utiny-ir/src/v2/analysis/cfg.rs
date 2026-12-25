//! Control-flow graph construction over `FunctionIrV2` blocks.

use crate::v2::inst::{BlockIrV2, FunctionIrV2, TerminatorV2};

/// Static control-flow graph of one function: block indices are the node
/// identities, `TerminatorV2` edges are the arcs.
pub struct ControlFlowGraph {
    /// Entry block index (clamped into range for defensive standalone use;
    /// `verify_ir_v2` already rejects an out-of-range entry).
    pub entry: usize,
    /// For every block: the jump/branch targets in edge order.
    pub successors: Vec<Vec<usize>>,
    /// For every block: the blocks that jump or branch into it.
    pub predecessors: Vec<Vec<usize>>,
    /// For every block: whether it is reachable from the entry block.
    pub reachable: Vec<bool>,
}

fn terminator_targets(terminator: &TerminatorV2) -> Vec<usize> {
    match terminator {
        TerminatorV2::Return { .. } => Vec::new(),
        TerminatorV2::Jump { target } => vec![*target],
        TerminatorV2::Branch { if_true, if_false } => vec![*if_true, *if_false],
        TerminatorV2::AsmGoto {
            targets,
            fallthrough,
            ..
        } => {
            let mut out = targets.clone();
            out.push(*fallthrough);
            out
        }
    }
}

fn block_targets(block: &BlockIrV2) -> impl Iterator<Item = usize> + '_ {
    terminator_targets(&block.terminator).into_iter()
}

impl ControlFlowGraph {
    /// Builds the CFG of `func` by walking terminator edges from the entry
    /// block. `E-IR-JUMP` verification already guarantees every target is in
    /// range; out-of-range edges are ignored here so the builder stays safe
    /// for standalone callers.
    pub fn build(func: &FunctionIrV2) -> ControlFlowGraph {
        let count = func.blocks.len();
        let mut successors: Vec<Vec<usize>> = vec![Vec::new(); count];
        let mut predecessors: Vec<Vec<usize>> = vec![Vec::new(); count];
        for (idx, block) in func.blocks.iter().enumerate() {
            for target in block_targets(block) {
                if target < count {
                    successors[idx].push(target);
                    predecessors[target].push(idx);
                }
            }
        }
        let mut reachable = vec![false; count];
        let entry = if count == 0 {
            0
        } else {
            func.entry.min(count - 1)
        };
        let mut worklist = vec![entry];
        while let Some(idx) = worklist.pop() {
            if reachable[idx] {
                continue;
            }
            reachable[idx] = true;
            for &target in &successors[idx] {
                if !reachable[target] {
                    worklist.push(target);
                }
            }
        }
        ControlFlowGraph {
            entry,
            successors,
            predecessors,
            reachable,
        }
    }
}

//! Post-lowering reachability pruning (`TEST-PY3-DCE`).
//!
//! A `py3/0.1` program embeds the whole `py_core_rt.py` runtime and the full
//! intrinsic family even when a minimal program only calls a handful of them.
//! Everything in the IR is only ever invoked through `CallDirect { function }`
//! or `MakeClosure { function }`, so a plain closure over those edges from the
//! `main` slot (index 0) is exact. Unreachable functions are dropped and the
//! remaining function indices are renumbered, shrinking verify/serialization
//! cost without touching runtime semantics.

use utiny_ir::v2::{FunctionIrV2, InstructionV2, ProgramIrV2};

fn referenced_functions(functions: &[FunctionIrV2], idx: usize) -> Vec<usize> {
    let mut targets = Vec::new();
    for block in &functions[idx].blocks {
        for inst in &block.instructions {
            match inst {
                InstructionV2::CallDirect { function } => targets.push(*function),
                InstructionV2::MakeClosure { function, .. } => targets.push(*function),
                InstructionV2::ConstFunc { function, .. } => targets.push(*function),
                _ => {}
            }
        }
    }
    targets
}

/// Drop functions unreachable from `main` (slot 0) and renumber the surviving
/// function indices in place. Order of the survivors is preserved, so the
/// module init / user function layout stays deterministic.
pub(super) fn prune_unreachable_functions(program: &mut ProgramIrV2) {
    let total = program.functions.len();
    let mut reachable = vec![false; total];
    let mut worklist = vec![0usize];
    reachable[0] = true;
    while let Some(idx) = worklist.pop() {
        for target in referenced_functions(&program.functions, idx) {
            if !reachable[target] {
                reachable[target] = true;
                worklist.push(target);
            }
        }
    }
    if reachable.iter().all(|kept| *kept) {
        return;
    }
    let mut remap = vec![usize::MAX; total];
    let mut kept = Vec::new();
    for (idx, function) in program.functions.drain(..).enumerate() {
        if reachable[idx] {
            remap[idx] = kept.len();
            kept.push(function);
        }
    }
    for function in &mut kept {
        for block in &mut function.blocks {
            for inst in &mut block.instructions {
                match inst {
                    InstructionV2::CallDirect { function: target } => {
                        *target = remap[*target];
                    }
                    InstructionV2::MakeClosure {
                        function: target, ..
                    } => {
                        *target = remap[*target];
                    }
                    InstructionV2::ConstFunc {
                        function: target, ..
                    } => {
                        *target = remap[*target];
                    }
                    _ => {}
                }
            }
        }
    }
    program.functions = kept;
}

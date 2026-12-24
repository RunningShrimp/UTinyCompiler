//! r18-c95: slot remapping helpers moved out of `global_expand` so every
//! crate file stays within the 300-line budget.

use super::*;

pub(super) fn max_used_slot(f: &FunctionIrV2) -> usize {
    let mut max = f.params.len().saturating_sub(1);
    for blk in &f.blocks {
        max = max.max(max_instruction_slot(&blk.instructions));
    }
    max
}

pub(super) fn max_instruction_slot(insts: &[InstructionV2]) -> usize {
    let mut max = 0usize;
    for inst in insts {
        if let InstructionV2::Local(slot, _)
        | InstructionV2::LoadLocal(slot)
        | InstructionV2::StoreLocal(slot) = inst
        {
            max = max.max(*slot);
        }
    }
    max
}

pub(super) fn remap_segment(seg: &[InstructionV2], base: usize) -> Vec<InstructionV2> {
    seg.iter()
        .map(|inst| match inst {
            InstructionV2::Local(slot, ty) => InstructionV2::Local(slot + base, *ty),
            InstructionV2::LoadLocal(slot) => InstructionV2::LoadLocal(slot + base),
            InstructionV2::StoreLocal(slot) => InstructionV2::StoreLocal(slot + base),
            other => other.clone(),
        })
        .collect()
}

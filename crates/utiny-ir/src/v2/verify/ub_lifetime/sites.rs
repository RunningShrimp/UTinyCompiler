//! Deterministic allocation-site numbering for the heap-lifecycle replay.

use std::collections::BTreeSet;

use super::state::allocation_site;

use crate::v2::inst::{FunctionIrV2, InstructionV2};
use crate::v2::module::ModuleIrV2;

/// Deterministic site numbering: one ordinal per heap-producing
/// instruction in (block, instruction) order, stable across replays.
pub(super) fn allocation_sites(
    module: &ModuleIrV2,
    func: &FunctionIrV2,
) -> (Vec<Vec<u32>>, BTreeSet<u32>) {
    let mut site_ids = Vec::with_capacity(func.blocks.len());
    let mut seeded = BTreeSet::new();
    let mut next_site = 0u32;
    for block in &func.blocks {
        let mut sites = Vec::with_capacity(block.instructions.len());
        for inst in &block.instructions {
            let extern_of = |idx: usize| module.imports.get(idx);
            // calloc zero-fills, so its sites start out initialized.
            let produces = match inst {
                InstructionV2::HeapAllocAt { .. } => true,
                InstructionV2::CallExtern { import_idx }
                | InstructionV2::CallExternVariadic { import_idx, .. } => extern_of(*import_idx)
                    .map(|i| allocation_site(&i.symbol))
                    .unwrap_or(false),
                _ => false,
            };
            if produces {
                if let InstructionV2::CallExtern { import_idx }
                | InstructionV2::CallExternVariadic { import_idx, .. } = inst
                {
                    if extern_of(*import_idx)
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

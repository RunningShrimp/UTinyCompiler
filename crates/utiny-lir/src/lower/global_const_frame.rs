//! r18-c96 B2-R1: whole-program const initializer groups must not replay a
//! stack/frame/return address; the shared classification lives here so the
//! LIR route (`expand_module_globals`) and the verified-IR route
//! (`reject_const_frame_addr_in_globals`) agree.

use super::*;

/// The legacy per-cell run starts with its `Local(slot, cell_ptr_ty)` binding
/// declaration; only the cell's own tail trailer marks it const.
fn legacy_segment_is_const(seg: &[InstructionV2]) -> bool {
    let Some(InstructionV2::Local(slot, ptr_ty)) = seg.first() else {
        return false;
    };
    super::global_segments::has_const_trailer(seg, *slot, *ptr_ty)
}

/// Legacy per-cell runs: binding triple, initializer, optional `MarkReadonly`
/// trailer are contiguous per cell. Returns each run with its const flag.
pub(super) fn split_legacy_segments(insts: &[InstructionV2]) -> Vec<(bool, Vec<InstructionV2>)> {
    let mut segments: Vec<(bool, Vec<InstructionV2>)> = Vec::new();
    let mut current: Vec<InstructionV2> = Vec::new();
    for inst in insts {
        match inst {
            InstructionV2::GlobalCell { .. } => {
                // The per-cell run carries its own slot declaration: the
                // frontend emits Local(slot, ty) immediately before
                // GlobalCell. Keep the declaration inside the run, or the
                // spliced prelude would StoreLocal into a slot the LIR
                // slot map never saw declared.
                let pending_decl = if matches!(current.last(), Some(InstructionV2::Local(..))) {
                    current.pop()
                } else {
                    None
                };
                if pending_decl.is_none() {
                    // W9M-3: a reference to a cell another TU owns is bound
                    // where it is used, with no slot declaration of its own.
                    // It belongs to the run in progress: a split here would
                    // detach a const trailer from its run.
                    current.push(inst.clone());
                    continue;
                }
                if !current.is_empty() {
                    let is_const = legacy_segment_is_const(&current);
                    segments.push((is_const, std::mem::take(&mut current)));
                }
                if let Some(decl) = pending_decl {
                    current.push(decl);
                }
                current.push(inst.clone());
            }
            other => current.push(other.clone()),
        }
    }
    if !current.is_empty() {
        let is_const = legacy_segment_is_const(&current);
        segments.push((is_const, current));
    }
    segments
}

/// First stack/frame/return address producer in a synthetic init function's
/// const groups (bind-all-first or legacy per-cell runs).
pub(super) fn init_const_frame_addr(
    insts: &[InstructionV2],
    table: &TypeTable,
) -> Option<&'static str> {
    if let Some(parsed) = super::global_segments::parse_bind_all_first(insts, table) {
        return parsed.const_frame_addr();
    }
    split_legacy_segments(insts)
        .into_iter()
        .find_map(|(is_const, seg)| {
            if is_const {
                super::global_segments::frame_addr_producer(&seg)
            } else {
                None
            }
        })
}

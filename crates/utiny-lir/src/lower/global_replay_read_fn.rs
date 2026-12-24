//! r18-c94/c95: narrow body/type-driven entry simulator replacing the
//! c90-c92 mutable-replay taint analysis.
//!
//! WholeProgram c11-emit replays a mutable file-scope cell into the entry
//! function only when reading the cell's scalar content is the whole program.
//! The simulator assigns a small provenance lattice to stack values:
//! `Clean`, `Const`, `CellPtr` (a safe cell's storage pointer),
//! `ElemPtr`/`ElemPtrArith` (a bounded pointer loaded from the cell or literal
//! array), and `PtrArray`/`ScalarArray` (an array value loaded from a cell).
//! r18-c95 bounds every index/offset to a non-negative constant within the
//! recorded literal or array length; dynamic indices reject.

use std::collections::{BTreeMap, BTreeSet};

use super::global_replay_fn::is_read_only_inst;
use super::global_replay_read_types::Val;
use super::global_replay_shape::SafeShape;
use super::global_replay_sim::Sim;
use super::*;

type Slots = BTreeMap<usize, Val>;

/// Why the entry function is not a narrow read-only replay site.
pub(super) enum EntryReject {
    /// A mutable cell whose initializer is not a pure string literal.
    Cell(String),
    /// Any instruction/terminator shape outside the narrow whitelist.
    Shape,
}

pub(super) fn entry_is_read_only(
    f: &FunctionIrV2,
    mutable_names: &BTreeSet<String>,
    safe_shapes: &BTreeMap<String, SafeShape>,
    init_indices: &[usize],
    table: &TypeTable,
) -> Result<(), EntryReject> {
    let nblocks = f.blocks.len();
    if f.entry >= nblocks {
        return Err(EntryReject::Shape);
    }
    for blk in &f.blocks {
        for inst in &blk.instructions {
            if !is_read_only_inst(inst, init_indices) {
                return Err(EntryReject::Shape);
            }
        }
        if !matches!(
            blk.terminator,
            TerminatorV2::Return { .. } | TerminatorV2::Jump { .. } | TerminatorV2::Branch { .. }
        ) {
            return Err(EntryReject::Shape);
        }
    }
    let sim = Sim::new(mutable_names, safe_shapes, init_indices, table);
    let mut reached: Vec<Option<Slots>> = vec![None; nblocks];
    reached[f.entry] = Some(Slots::new());
    let mut work = vec![f.entry];
    while let Some(bidx) = work.pop() {
        let Some(mut slots) = reached[bidx].clone() else {
            continue;
        };
        let mut stack: Vec<Val> = Vec::new();
        let mut after_global = false;
        for inst in &f.blocks[bidx].instructions {
            let is_global = matches!(inst, InstructionV2::GlobalCell { .. });
            sim.inst(inst, &mut stack, &mut slots, after_global)?;
            after_global = is_global && matches!(stack.last(), Some(Val::CellPtr(_)));
        }
        match &f.blocks[bidx].terminator {
            TerminatorV2::Return { count } => {
                if stack.len() != *count || stack.iter().any(|v| !v.is_scalar()) {
                    return Err(EntryReject::Shape);
                }
            }
            TerminatorV2::Jump { target } => {
                if !stack.is_empty() || *target >= nblocks {
                    return Err(EntryReject::Shape);
                }
                enqueue(*target, &slots, &mut reached, &mut work)?;
            }
            TerminatorV2::Branch { if_true, if_false } => {
                let Some(cond) = stack.pop() else {
                    return Err(EntryReject::Shape);
                };
                if !stack.is_empty()
                    || !cond.is_scalar()
                    || *if_true >= nblocks
                    || *if_false >= nblocks
                {
                    return Err(EntryReject::Shape);
                }
                enqueue(*if_true, &slots, &mut reached, &mut work)?;
                enqueue(*if_false, &slots, &mut reached, &mut work)?;
            }
            _ => return Err(EntryReject::Shape),
        }
    }
    Ok(())
}

/// Local slots carry only Clean or the prologue-binding CellPtr, so block
/// states merge only when equal; any disagreement is conservatively rejected.
fn enqueue(
    target: usize,
    slots: &Slots,
    reached: &mut [Option<Slots>],
    work: &mut Vec<usize>,
) -> Result<(), EntryReject> {
    match &mut reached[target] {
        None => {
            reached[target] = Some(slots.clone());
            work.push(target);
            Ok(())
        }
        Some(existing) if *existing == *slots => Ok(()),
        Some(_) => Err(EntryReject::Shape),
    }
}

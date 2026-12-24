//! r18-c94: narrow body/type-driven entry simulator replacing the c90-c92
//! mutable-replay taint analysis.
//!
//! WholeProgram c11-emit replays a mutable file-scope cell into the entry
//! function only when reading the cell's scalar content is the whole program.
//! The simulator assigns a small provenance lattice to stack values:
//! `Clean`, `CellPtr` (a safe literal cell's storage pointer from `GlobalCell`),
//! `ElemPtr` (a pointer value loaded out of that cell, for example a literal
//! data pointer), `ElemPtrArith` (`ElemPtr` advanced by a clean offset),
//! `PtrArray` / `ScalarArray` (an array value loaded out of a safe cell).
//!
//! Only direct scalar content reads are accepted: the prologue binding triple
//! `GlobalCell; StoreLocal` may keep a `CellPtr` in its local slot, the slot
//! may be loaded and dereferenced to a pointer/array/scalar element, and an
//! `ElemPtr` may advance by a clean offset to a scalar load. Every other use
//! (`PtrAddAt` on `CellPtr`, any `CastAt`/`CompareAt`/`IntOpAt`/`FloatOpAt`/
//! `StoreLocal`/`Return`/`Branch` touching a pointer, non-scalar loads, calls
//! carrying pointers) rejects the whole entry with `E-LIR-UNSUPPORTED-INST`.

use std::collections::{BTreeMap, BTreeSet};

use super::global_replay_fn::is_read_only_inst;
use super::global_replay_read_types::{
    ElemKind, Val, array_elem_kind, cell_load_kind, target_scalar,
};
use super::*;

type Slots = BTreeMap<usize, Val>;

/// Why the entry function is not a narrow read-only replay site.
pub(super) enum EntryReject {
    /// A mutable cell whose initializer is not a pure string literal.
    Cell(String),
    /// Any instruction/terminator shape outside the narrow whitelist.
    Shape,
}

struct Sim<'a> {
    mutable: &'a BTreeSet<String>,
    safe: &'a BTreeSet<String>,
    inits: &'a [usize],
    table: &'a TypeTable,
}

pub(super) fn entry_is_read_only(
    f: &FunctionIrV2,
    mutable_names: &BTreeSet<String>,
    safe_literals: &BTreeSet<String>,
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
    let sim = Sim {
        mutable: mutable_names,
        safe: safe_literals,
        inits: init_indices,
        table,
    };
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
            after_global = is_global && matches!(stack.last(), Some(Val::CellPtr));
        }
        match &f.blocks[bidx].terminator {
            TerminatorV2::Return { count } => {
                if stack.len() != *count || stack.iter().any(|v| *v != Val::Clean) {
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
                    || cond != Val::Clean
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

impl Sim<'_> {
    fn inst(
        &self,
        inst: &InstructionV2,
        stack: &mut Vec<Val>,
        slots: &mut Slots,
        after_global: bool,
    ) -> Result<(), EntryReject> {
        match inst {
            InstructionV2::Local(..) => Ok(()),
            InstructionV2::LoadLocal(slot) => {
                stack.push(slots.get(slot).copied().unwrap_or(Val::Clean));
                Ok(())
            }
            InstructionV2::StoreLocal(slot) => {
                let value = pop(stack)?;
                match value {
                    Val::Clean => {
                        slots.remove(slot);
                        Ok(())
                    }
                    Val::CellPtr if after_global => {
                        slots.insert(*slot, Val::CellPtr);
                        Ok(())
                    }
                    _ => Err(EntryReject::Shape),
                }
            }
            InstructionV2::GlobalCell { name, .. } => {
                if !self.mutable.contains(name) {
                    stack.push(Val::Clean);
                } else if self.safe.contains(name) {
                    stack.push(Val::CellPtr);
                } else {
                    return Err(EntryReject::Cell(name.clone()));
                }
                Ok(())
            }
            InstructionV2::ConstInt { .. }
            | InstructionV2::ConstFloat { .. }
            | InstructionV2::ConstBool(..)
            | InstructionV2::ConstNull(..)
            | InstructionV2::ConstUnit => {
                stack.push(Val::Clean);
                Ok(())
            }
            InstructionV2::LoadPtrAt { ptr_ty, .. } => {
                let ptr = pop(stack)?;
                let out = match ptr {
                    Val::Clean => Val::Clean,
                    Val::CellPtr => {
                        cell_load_kind(self.table, *ptr_ty).ok_or(EntryReject::Shape)?
                    }
                    Val::ElemPtr | Val::ElemPtrArith if target_scalar(self.table, *ptr_ty) => {
                        Val::Clean
                    }
                    _ => return Err(EntryReject::Shape),
                };
                stack.push(out);
                Ok(())
            }
            InstructionV2::PtrAddAt { .. } => {
                let offset = pop(stack)?;
                let base = pop(stack)?;
                if offset != Val::Clean {
                    return Err(EntryReject::Shape);
                }
                let out = match base {
                    Val::Clean => Val::Clean,
                    Val::ElemPtr | Val::ElemPtrArith => Val::ElemPtrArith,
                    _ => return Err(EntryReject::Shape),
                };
                stack.push(out);
                Ok(())
            }
            InstructionV2::IndexArrayAt { ty, .. } => {
                let index = pop(stack)?;
                let array = pop(stack)?;
                if index != Val::Clean {
                    return Err(EntryReject::Shape);
                }
                let elem = array_elem_kind(self.table, *ty);
                let out = match (array, elem) {
                    (Val::Clean, _) => Val::Clean,
                    (Val::CellPtr | Val::PtrArray, Some(ElemKind::Pointer)) => Val::ElemPtr,
                    (Val::CellPtr | Val::ScalarArray, Some(ElemKind::Scalar)) => Val::Clean,
                    (Val::ElemPtr | Val::ElemPtrArith, Some(ElemKind::Scalar)) => Val::Clean,
                    _ => return Err(EntryReject::Shape),
                };
                stack.push(out);
                Ok(())
            }
            InstructionV2::CastAt { .. } => {
                expect_clean(stack)?;
                stack.push(Val::Clean);
                Ok(())
            }
            InstructionV2::CompareAt { .. } => {
                expect_clean(stack)?;
                expect_clean(stack)?;
                stack.push(Val::Clean);
                Ok(())
            }
            InstructionV2::IntOpAt { op, .. } => {
                let arity = if matches!(op, IntOp::Neg | IntOp::BitNot) {
                    1
                } else {
                    2
                };
                pop_clean_push(stack, arity)
            }
            InstructionV2::FloatOpAt { op, .. } => {
                let arity = if matches!(op, FloatOp::Neg) { 1 } else { 2 };
                pop_clean_push(stack, arity)
            }
            InstructionV2::Drop => {
                expect_clean(stack)?;
                Ok(())
            }
            InstructionV2::CallDirect { function } => {
                if !self.inits.contains(function) || stack.iter().any(|v| *v != Val::Clean) {
                    return Err(EntryReject::Shape);
                }
                Ok(())
            }
            _ => Err(EntryReject::Shape),
        }
    }
}

fn pop(stack: &mut Vec<Val>) -> Result<Val, EntryReject> {
    stack.pop().ok_or(EntryReject::Shape)
}

fn expect_clean(stack: &mut Vec<Val>) -> Result<(), EntryReject> {
    if pop(stack)? == Val::Clean {
        Ok(())
    } else {
        Err(EntryReject::Shape)
    }
}

fn pop_clean_push(stack: &mut Vec<Val>, count: usize) -> Result<(), EntryReject> {
    for _ in 0..count {
        expect_clean(stack)?;
    }
    stack.push(Val::Clean);
    Ok(())
}

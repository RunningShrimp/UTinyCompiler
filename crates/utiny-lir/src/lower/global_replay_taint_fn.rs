//! r18-c90 (B5): entry-only read-only and address-taint analysis for mutable
//! replay cells. Kept beside `global_replay_fn` so each crate file stays within
//! the 300-line budget.
//!
//! Taint states: 0 clean, 1 cell storage address (`GlobalCell`/`&cell` and
//! casts/arithmetic on it), 2 pointer value loaded out of a replay cell (for
//! example the string-literal address in `const char *p`). Deriving a pointer
//! into scalar loads or casting either state to an integer keeps the taint;
//! only scalar loads from state 2 (the literal's actual bytes) clear it.

use std::collections::{BTreeMap, BTreeSet};

use super::global_replay_fn::is_read_only_inst;
use super::*;

pub(super) fn entry_is_read_only(
    f: &FunctionIrV2,
    mutable_names: &BTreeSet<String>,
    init_indices: &[usize],
    table: &TypeTable,
) -> bool {
    for blk in &f.blocks {
        for inst in &blk.instructions {
            if !is_read_only_inst(inst, init_indices) {
                return false;
            }
        }
        if !matches!(
            blk.terminator,
            TerminatorV2::Return { .. } | TerminatorV2::Jump { .. } | TerminatorV2::Branch { .. }
        ) {
            return false;
        }
    }
    let nblocks = f.blocks.len();
    if f.entry >= nblocks {
        return false;
    }
    let mut reachable = vec![false; nblocks];
    let mut in_taint: Vec<BTreeMap<usize, u8>> = vec![BTreeMap::new(); nblocks];
    reachable[f.entry] = true;
    let mut changed = true;
    while changed {
        changed = false;
        for bidx in 0..nblocks {
            if !reachable[bidx] {
                continue;
            }
            let mut tainted = in_taint[bidx].clone();
            let mut stack: Vec<u8> = Vec::new();
            for inst in &f.blocks[bidx].instructions {
                if !simulate_inst(
                    inst,
                    &mut stack,
                    &mut tainted,
                    mutable_names,
                    init_indices,
                    table,
                ) {
                    return false;
                }
            }
            match &f.blocks[bidx].terminator {
                TerminatorV2::Return { count } => {
                    if stack.len() != *count || stack.iter().any(|&t| t != 0) {
                        return false;
                    }
                }
                TerminatorV2::Jump { target } => {
                    if !stack.is_empty() || *target >= nblocks {
                        return false;
                    }
                    if merge_taint(*target, &tainted, &mut reachable, &mut in_taint) {
                        changed = true;
                    }
                }
                TerminatorV2::Branch { if_true, if_false } => {
                    // A branch terminator consumes its bool condition operand.
                    if stack.pop().is_none() || !stack.is_empty() {
                        return false;
                    }
                    if *if_true >= nblocks || *if_false >= nblocks {
                        return false;
                    }
                    if merge_taint(*if_true, &tainted, &mut reachable, &mut in_taint) {
                        changed = true;
                    }
                    if merge_taint(*if_false, &tainted, &mut reachable, &mut in_taint) {
                        changed = true;
                    }
                }
                _ => return false,
            }
        }
    }
    true
}

fn merge_taint(
    target: usize,
    tainted: &BTreeMap<usize, u8>,
    reachable: &mut [bool],
    in_taint: &mut [BTreeMap<usize, u8>],
) -> bool {
    let mut changed = !reachable[target];
    reachable[target] = true;
    for (&slot, &value) in tainted {
        if value == 0 {
            continue;
        }
        let entry = in_taint[target].entry(slot).or_insert(0);
        let merged = combine_taint(*entry, value);
        if merged != *entry {
            *entry = merged;
            changed = true;
        }
    }
    changed
}

fn combine_taint(a: u8, b: u8) -> u8 {
    if a == 1 || b == 1 {
        1
    } else if a == 2 || b == 2 {
        2
    } else {
        0
    }
}

fn simulate_inst(
    inst: &InstructionV2,
    stack: &mut Vec<u8>,
    tainted: &mut BTreeMap<usize, u8>,
    mutable_names: &BTreeSet<String>,
    init_indices: &[usize],
    table: &TypeTable,
) -> bool {
    match inst {
        InstructionV2::Local(..) => true,
        InstructionV2::LoadLocal(slot) => {
            stack.push(*tainted.get(slot).unwrap_or(&0));
            true
        }
        InstructionV2::StoreLocal(slot) => {
            let Some(value) = stack.pop() else {
                return false;
            };
            if value == 0 {
                tainted.remove(slot);
            } else {
                tainted.insert(*slot, value);
            }
            true
        }
        InstructionV2::GlobalCell { name, .. } => {
            stack.push(if mutable_names.contains(name) { 1 } else { 0 });
            true
        }
        InstructionV2::ConstInt { .. }
        | InstructionV2::ConstFloat { .. }
        | InstructionV2::ConstBool(..)
        | InstructionV2::ConstNull(..)
        | InstructionV2::ConstUnit => {
            stack.push(0);
            true
        }
        InstructionV2::LoadPtrAt { ptr_ty, .. } => {
            let Some(ptr) = stack.pop() else {
                return false;
            };
            let carries_address = loaded_target_carries_address(table, *ptr_ty);
            let value = if ptr == 0 {
                0
            } else if carries_address {
                2
            } else if ptr == 1 {
                1
            } else {
                0
            };
            stack.push(value);
            true
        }
        InstructionV2::PtrAddAt { .. } => {
            let Some(offset) = stack.pop() else {
                return false;
            };
            let Some(base) = stack.pop() else {
                return false;
            };
            stack.push(combine_taint(offset, base));
            true
        }
        InstructionV2::IndexArrayAt { ty, .. } => {
            let Some(index) = stack.pop() else {
                return false;
            };
            let Some(array) = stack.pop() else {
                return false;
            };
            let base = if array_element_carries_address(table, *ty) && array != 0 {
                2
            } else {
                0
            };
            stack.push(combine_taint(base, index));
            true
        }
        InstructionV2::CastAt { .. } => {
            let Some(value) = stack.pop() else {
                return false;
            };
            stack.push(value);
            true
        }
        InstructionV2::CompareAt { .. } => {
            if pop_operand_taint(stack, 2).is_none() {
                return false;
            }
            stack.push(0);
            true
        }
        InstructionV2::IntOpAt { op, .. } => {
            let arity = if matches!(op, IntOp::Neg | IntOp::BitNot) {
                1
            } else {
                2
            };
            push_operand_taint(stack, arity)
        }
        InstructionV2::FloatOpAt { op, .. } => {
            let arity = if matches!(op, FloatOp::Neg) { 1 } else { 2 };
            push_operand_taint(stack, arity)
        }
        InstructionV2::Drop => stack.pop().is_some(),
        InstructionV2::CallDirect { function } => init_indices.contains(function),
        _ => false,
    }
}

fn pop_operand_taint(stack: &mut Vec<u8>, count: usize) -> Option<u8> {
    let mut tainted = 0;
    let mut i = 0;
    while i < count {
        let value = stack.pop()?;
        tainted = combine_taint(tainted, value);
        i += 1;
    }
    Some(tainted)
}

fn push_operand_taint(stack: &mut Vec<u8>, count: usize) -> bool {
    let Some(tainted) = pop_operand_taint(stack, count) else {
        return false;
    };
    stack.push(tainted);
    true
}

fn loaded_target_carries_address(table: &TypeTable, ptr_ty: TypeId) -> bool {
    let resolved = table.unwrap_named(ptr_ty);
    let Some(TypeKind::Pointer { target, .. }) = table.get(resolved) else {
        return true;
    };
    !is_scalar_value(table, *target)
}

fn array_element_carries_address(table: &TypeTable, array_ty: TypeId) -> bool {
    let resolved = table.unwrap_named(array_ty);
    let Some(TypeKind::Array { elem, .. }) = table.get(resolved) else {
        return true;
    };
    !is_scalar_value(table, *elem)
}

fn is_scalar_value(table: &TypeTable, ty: TypeId) -> bool {
    let resolved = table.unwrap_named(ty);
    matches!(
        table.get(resolved),
        Some(TypeKind::Unit)
            | Some(TypeKind::Bool)
            | Some(TypeKind::Int { .. })
            | Some(TypeKind::Float { .. })
            | Some(TypeKind::Complex { .. })
            | Some(TypeKind::Enum { .. })
    )
}

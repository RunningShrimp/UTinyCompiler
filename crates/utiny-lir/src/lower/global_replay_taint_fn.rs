//! r18-c90 (B5) / r18-c91 / r18-c92: entry-only read-only and address-taint
//! analysis for mutable replay cells. Kept beside `global_replay_fn` so each
//! crate file stays within the 300-line budget.
//!
//! Taint states: 0 clean, 1 cell storage address (`GlobalCell`/`&cell`), 2
//! pointer value loaded out of a replay cell (for example the string-literal
//! address in `const char *p`), 3 address bits/address relation derived by
//! integer or pointer arithmetic (`IntOpAt`/`FloatOpAt`/`PtrAddAt`, tainted
//! array indices). A stack/slot value also records whether it is a proven null
//! pointer constant, so pointer `Eq`/`Ne` against null stays clean only for
//! non-state-3 operands. Scalar loads from state 2 (the literal's actual
//! bytes) and pointer-to-bool non-null tests clear taint unless state 3;
//! integer/float comparisons, int-to-bool casts, branch conditions and returns
//! keep it.

use std::collections::{BTreeMap, BTreeSet};

use super::global_replay_fn::is_read_only_inst;
use super::global_replay_taint_state::{
    CLEAN, Taint, cast_result, clean_value, combine_taint, derived, index_result, is_bool_type,
    is_pointer_type, load_ptr_result, merge_state, ptr_add_result, taint,
};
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
    let mut in_taint: Vec<BTreeMap<usize, Taint>> = vec![BTreeMap::new(); nblocks];
    reachable[f.entry] = true;
    let mut changed = true;
    while changed {
        changed = false;
        for bidx in 0..nblocks {
            if !reachable[bidx] {
                continue;
            }
            let mut tainted = in_taint[bidx].clone();
            let mut stack: Vec<Taint> = Vec::new();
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
                    if stack.len() != *count || stack.iter().any(|v| v.state != 0) {
                        return false;
                    }
                }
                TerminatorV2::Jump { target } => {
                    if !stack.is_empty() || *target >= nblocks {
                        return false;
                    }
                    if merge_state(*target, &tainted, &mut reachable, &mut in_taint) {
                        changed = true;
                    }
                }
                TerminatorV2::Branch { if_true, if_false } => {
                    // A branch consumes its bool condition; a tainted condition
                    // would leak address bits through control flow.
                    let Some(cond) = stack.pop() else {
                        return false;
                    };
                    if !stack.is_empty()
                        || cond.state != 0
                        || *if_true >= nblocks
                        || *if_false >= nblocks
                    {
                        return false;
                    }
                    if merge_state(*if_true, &tainted, &mut reachable, &mut in_taint) {
                        changed = true;
                    }
                    if merge_state(*if_false, &tainted, &mut reachable, &mut in_taint) {
                        changed = true;
                    }
                }
                _ => return false,
            }
        }
    }
    true
}

fn simulate_inst(
    inst: &InstructionV2,
    stack: &mut Vec<Taint>,
    tainted: &mut BTreeMap<usize, Taint>,
    mutable_names: &BTreeSet<String>,
    init_indices: &[usize],
    table: &TypeTable,
) -> bool {
    match inst {
        InstructionV2::Local(..) => true,
        InstructionV2::LoadLocal(slot) => {
            stack.push(tainted.get(slot).copied().unwrap_or_default());
            true
        }
        InstructionV2::StoreLocal(slot) => {
            let Some(value) = stack.pop() else {
                return false;
            };
            if clean_value(value) {
                tainted.remove(slot);
            } else {
                tainted.insert(*slot, value);
            }
            true
        }
        InstructionV2::GlobalCell { name, .. } => {
            stack.push(taint(u8::from(mutable_names.contains(name))));
            true
        }
        InstructionV2::ConstNull(..) | InstructionV2::ConstInt { bits: 0, .. } => {
            stack.push(Taint {
                state: 0,
                null: true,
                unsafe_deref: false,
            });
            true
        }
        InstructionV2::ConstInt { .. }
        | InstructionV2::ConstFloat { .. }
        | InstructionV2::ConstBool(..)
        | InstructionV2::ConstUnit => {
            stack.push(CLEAN);
            true
        }
        InstructionV2::LoadPtrAt { ptr_ty, .. } => {
            let Some(ptr) = stack.pop() else { return false };
            stack.push(load_ptr_result(ptr, table, *ptr_ty));
            true
        }
        InstructionV2::PtrAddAt { ptr_ty, .. } => {
            let Some(offset) = stack.pop() else {
                return false;
            };
            let Some(base) = stack.pop() else {
                return false;
            };
            stack.push(ptr_add_result(base, offset, table, *ptr_ty));
            true
        }
        InstructionV2::IndexArrayAt { ty, .. } => {
            let Some(index) = stack.pop() else {
                return false;
            };
            let Some(array) = stack.pop() else {
                return false;
            };
            stack.push(index_result(array, index, table, *ty));
            true
        }
        InstructionV2::CastAt { from, to, mode, .. } => {
            let Some(value) = stack.pop() else {
                return false;
            };
            let pointer_to_bool = *mode == CastMode::ScalarToBool
                && is_pointer_type(table, *from)
                && is_bool_type(table, *to);
            stack.push(cast_result(
                value,
                table,
                *from,
                *to,
                *mode,
                pointer_to_bool,
            ));
            true
        }
        InstructionV2::CompareAt { ty, op, .. } => {
            let Some(rhs) = stack.pop() else { return false };
            let Some(lhs) = stack.pop() else { return false };
            let null_test = is_pointer_type(table, *ty)
                && matches!(op, CompareOpV2::Eq | CompareOpV2::Ne)
                && lhs.state != 3
                && rhs.state != 3
                && !lhs.unsafe_deref
                && !rhs.unsafe_deref
                && (lhs.null || rhs.null);
            let state = if null_test {
                0
            } else {
                combine_taint(lhs.state, rhs.state)
            };
            stack.push(Taint {
                state,
                null: false,
                unsafe_deref: state != 0,
            });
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

fn push_operand_taint(stack: &mut Vec<Taint>, count: usize) -> bool {
    let mut touched = false;
    for _ in 0..count {
        let Some(value) = stack.pop() else {
            return false;
        };
        touched |= value.state != 0;
    }
    stack.push(if touched { derived(true) } else { CLEAN });
    true
}

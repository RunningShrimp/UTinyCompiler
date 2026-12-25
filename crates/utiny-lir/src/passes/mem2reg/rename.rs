//! Dominator-tree renaming for mem2reg: walks the dominator tree carrying one
//! current value per promoted slot, rewrites loads into those values, absorbs
//! stores, and records phi incomings at each predecessor's terminator.

use std::collections::{BTreeMap, BTreeSet};

use super::super::cfg::{self, Cfg};
use crate::{LirBlock, LirFunction, LirInst, LirTerminator, LirType, Reg};

/// Block ids a terminator can jump to, duplicates included.
pub(super) fn terminator_ids(t: &LirTerminator) -> Vec<usize> {
    match t {
        LirTerminator::Jump(target) => vec![*target],
        LirTerminator::Branch {
            if_true, if_false, ..
        } => vec![*if_true, *if_false],
        LirTerminator::AsmGoto {
            targets,
            fallthrough,
            ..
        } => {
            let mut out = targets.clone();
            out.push(*fallthrough);
            out
        }
        LirTerminator::Return(_) | LirTerminator::Trap { .. } | LirTerminator::Unreachable => {
            Vec::new()
        }
    }
}

/// Walks every reachable block once; returns whether loads or stores were
/// rewritten and the destinations of the loads it consumed.
pub(super) fn rename(
    f: &mut LirFunction,
    cfg: &Cfg,
    slot_ty: &BTreeMap<Reg, LirType>,
    phis: &BTreeMap<(Reg, usize), Reg>,
    zeros: &BTreeMap<Reg, Reg>,
) -> (bool, BTreeSet<Reg>) {
    let mut consumed: BTreeSet<Reg> = BTreeSet::new();
    let mut changed = false;
    // The zero seeds guarantee every promoted slot has a current value from the
    // start, even on paths that never store.
    let mut current: BTreeMap<Reg, Reg> = zeros.clone();
    // Dominator-tree depth-first work stack; each frame snapshots the current
    // values at the parent's exit so siblings and post-dominator joins see the
    // state their immediate dominator leaves behind.
    let mut stack: Vec<(usize, BTreeMap<Reg, Reg>)> = vec![(cfg.entry, current.clone())];
    while let Some((block, snapshot)) = stack.pop() {
        current = snapshot;
        changed |= process_block(f, block, &mut current, slot_ty, phis, &mut consumed);
        record_phi_incomings(f, block, &current, phis);
        for child in cfg.children.get(&block).into_iter().flatten() {
            stack.push((*child, current.clone()));
        }
    }
    (changed, consumed)
}

/// One slot update in instruction order: a placed phi defines the slot, a load
/// reads it, a store writes it. Stores keep their instruction position because
/// `replace_uses` may have rewritten their source by apply time.
enum Action {
    PhiDef(Reg, Reg),
    Load(Reg, Reg),
    Store(usize, Reg),
}

/// Resolves phis of promoted slots, replaces loads and absorbs stores in one
/// in-order sweep of the block.
fn process_block(
    f: &mut LirFunction,
    block: usize,
    current: &mut BTreeMap<Reg, Reg>,
    slot_ty: &BTreeMap<Reg, LirType>,
    phis: &BTreeMap<(Reg, usize), Reg>,
    consumed: &mut BTreeSet<Reg>,
) -> bool {
    let Some(index) = cfg::block_index(f, block) else {
        return false;
    };
    let actions = collect_actions(&f.blocks[index], slot_ty, phis);
    let mut changed = false;
    for action in actions {
        match action {
            Action::PhiDef(slot, phi_dst) => {
                current.insert(slot, phi_dst);
            }
            Action::Load(load_dst, slot) => {
                // Always available: the zero seeds put an entry-block
                // definition behind every slot before the walk starts.
                if let Some(&value) = current.get(&slot) {
                    cfg::replace_uses(f, load_dst, value);
                    consumed.insert(load_dst);
                    changed = true;
                }
            }
            Action::Store(position, slot) => {
                // Read the source fresh: an earlier load replacement may have
                // rewritten it.
                let Some(LirInst::Store { src, .. }) = f.blocks[index].insts.get(position) else {
                    continue;
                };
                current.insert(slot, *src);
                changed = true;
            }
        }
    }
    changed
}

/// The slot updates of one block in instruction order. Actions must replay in
/// that order: a load that follows a store in the same block must see the
/// stored value, not the seed. Nothing is removed here, so instruction
/// positions stay valid until apply time.
fn collect_actions(
    block: &LirBlock,
    slot_ty: &BTreeMap<Reg, LirType>,
    phis: &BTreeMap<(Reg, usize), Reg>,
) -> Vec<Action> {
    let mut actions: Vec<Action> = Vec::new();
    for (position, inst) in block.insts.iter().enumerate() {
        match inst {
            LirInst::Phi { dst, .. } => {
                let placed = phis.iter().find(|(_, d)| **d == *dst).map(|((s, _), _)| *s);
                if let Some(slot) = placed {
                    actions.push(Action::PhiDef(slot, *dst));
                }
            }
            LirInst::Load { dst, addr, .. } if slot_ty.contains_key(addr) => {
                actions.push(Action::Load(*dst, *addr));
            }
            LirInst::Store { addr, .. } if slot_ty.contains_key(addr) => {
                actions.push(Action::Store(position, *addr));
            }
            _ => {}
        }
    }
    actions
}

/// At the end of `block`, gives every phi of a promoted slot in a successor the
/// incoming `(block, current value)`. A branch that lists the same target twice
/// contributes one edge.
fn record_phi_incomings(
    f: &mut LirFunction,
    block: usize,
    current: &BTreeMap<Reg, Reg>,
    phis: &BTreeMap<(Reg, usize), Reg>,
) {
    let Some(index) = cfg::block_index(f, block) else {
        return;
    };
    let targets = terminator_ids(&f.blocks[index].terminator);
    for target in dedup(targets) {
        for ((slot, phi_block), phi_dst) in phis {
            if *phi_block != target {
                continue;
            }
            let Some(&value) = current.get(slot) else {
                continue;
            };
            upsert_incoming(f, *phi_dst, block, value);
        }
    }
}

/// Sets or appends the incoming `(pred, value)` pair of the phi named `phi_dst`
/// in the block that defines it.
fn upsert_incoming(f: &mut LirFunction, phi_dst: Reg, pred: usize, value: Reg) {
    for b in &mut f.blocks {
        let found = b
            .insts
            .iter()
            .any(|i| matches!(i, LirInst::Phi { dst, .. } if *dst == phi_dst));
        if !found {
            continue;
        }
        for inst in &mut b.insts {
            if let LirInst::Phi { dst, incomings, .. } = inst {
                if *dst == phi_dst {
                    match incomings.iter_mut().find(|(p, _)| *p == pred) {
                        Some(pair) => pair.1 = value,
                        None => incomings.push((pred, value)),
                    }
                    return;
                }
            }
        }
    }
}

fn dedup(mut ids: Vec<usize>) -> Vec<usize> {
    let mut seen = BTreeSet::new();
    ids.retain(|id| seen.insert(*id));
    ids
}

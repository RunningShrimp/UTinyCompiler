//! mem2reg cleanup: removes the promoted allocas and the loads and stores they
//! absorbed, then prunes redundant phis and zero seeds to a fixpoint.

use std::collections::{BTreeMap, BTreeSet};

use super::super::cfg;
use super::SlotInfo;
use super::slots::terminator_uses;
use crate::{LirFunction, LirInst, Reg};

/// Removes the promoted allocas, the loads they replaced and the stores they
/// absorbed; then prunes redundant phis and zero seeds to a fixpoint.
pub(super) fn cleanup(
    f: &mut LirFunction,
    slots: &[SlotInfo],
    zeros: &BTreeMap<Reg, Reg>,
    consumed_loads: &BTreeSet<Reg>,
) -> bool {
    let slots: BTreeSet<Reg> = slots.iter().map(|s| s.slot).collect();
    let mut changed = false;
    for b in &mut f.blocks {
        let before = b.insts.len();
        b.insts.retain(|i| match i {
            LirInst::Load { dst, .. } => !consumed_loads.contains(dst),
            LirInst::Store { addr, .. } => !slots.contains(addr),
            _ => true,
        });
        changed |= before != b.insts.len();
    }
    // Drop a promoted slot's Alloca once nothing reads or writes it; an
    // unpromoted Alloca (array temporaries, escapes) always stays.
    let used = used_regs(f);
    for b in &mut f.blocks {
        let before = b.insts.len();
        b.insts.retain(|i| match i {
            LirInst::Alloca { dst, .. } => !(slots.contains(dst) && !used.contains(dst)),
            _ => true,
        });
        changed |= before != b.insts.len();
    }
    changed |= prune_seeds_and_phis(f, zeros);
    changed
}

/// Every register any instruction operand or terminator operand reads.
fn used_regs(f: &LirFunction) -> BTreeSet<Reg> {
    let mut used = BTreeSet::new();
    for b in &f.blocks {
        for i in &b.insts {
            for u in i.uses() {
                used.insert(u);
            }
        }
        for u in terminator_uses(&b.terminator) {
            used.insert(u);
        }
    }
    used
}

/// Iterated phi pruning: an unused phi (or zero seed) goes, a phi with exactly
/// one incoming collapses to that value; repeats until nothing changes.
fn prune_seeds_and_phis(f: &mut LirFunction, zeros: &BTreeMap<Reg, Reg>) -> bool {
    let zero_regs: BTreeSet<Reg> = zeros.values().copied().collect();
    let mut changed = false;
    loop {
        if !prune_round(f, &zero_regs) {
            return changed;
        }
        changed = true;
    }
}

fn prune_round(f: &mut LirFunction, zero_regs: &BTreeSet<Reg>) -> bool {
    let mut changed = false;
    // Collapse single-incoming phis whose block has that one predecessor only;
    // a partial phi (fewer incomings than predecessors) must keep merging.
    let preds = pred_targets(f);
    let mut replacements: Vec<(Reg, Reg)> = Vec::new();
    for b in &f.blocks {
        let single_pred = matches!(preds.get(&b.id), Some(p) if p.len() == 1);
        for inst in &b.insts {
            if let LirInst::Phi { dst, incomings, .. } = inst {
                if let [(pred, value)] = incomings.as_slice() {
                    let only_pred = matches!(preds.get(&b.id), Some(p) if p.as_slice() == [*pred]);
                    if single_pred && only_pred && value != dst {
                        replacements.push((*dst, *value));
                    }
                }
            }
        }
    }
    for (from, to) in &replacements {
        changed |= cfg::replace_uses(f, *from, *to);
    }
    let used = used_regs(f);
    for b in &mut f.blocks {
        let before = b.insts.len();
        b.insts.retain(|i| match i {
            LirInst::Phi { dst, .. } => {
                !replacements.iter().any(|(from, _)| from == dst) && used.contains(dst)
            }
            LirInst::ConstInt { dst, .. }
            | LirInst::ConstBool { dst, .. }
            | LirInst::ConstFloat { dst, .. }
            | LirInst::ConstDyn { dst, .. } => !zero_regs.contains(dst) || used.contains(dst),
            _ => true,
        });
        changed |= before != b.insts.len();
    }
    changed
}

/// Deduplicated predecessor edges: `block -> sorted predecessor ids`.
fn pred_targets(f: &LirFunction) -> BTreeMap<usize, Vec<usize>> {
    let mut preds: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for b in &f.blocks {
        for t in dedup_ids(super::rename::terminator_ids(&b.terminator)) {
            preds.entry(t).or_default().insert(b.id);
        }
    }
    preds
        .into_iter()
        .map(|(k, v)| (k, v.into_iter().collect()))
        .collect()
}

fn dedup_ids(mut ids: Vec<usize>) -> Vec<usize> {
    let mut seen = BTreeSet::new();
    ids.retain(|id| seen.insert(*id));
    ids
}

//! SCCP rewriting: constant instructions replace their foldable originals in
//! place, constant branches become jumps, dead blocks go, and the jump chains
//! the folding leaves behind are merged away.

use std::collections::{BTreeMap, BTreeSet};

use super::super::cfg;
use super::{Analysis, Const, Lat};
use crate::{LirFunction, LirInst, LirTerminator};

pub(super) fn rewrite(f: &mut LirFunction, analysis: &Analysis) -> bool {
    let mut changed = false;
    // Dead blocks are dropped wholesale; their instructions are never folded.
    for b in &mut f.blocks {
        if !analysis.exec_blocks.contains(&b.id) {
            continue;
        }
        for inst in &mut b.insts {
            let Some(d) = inst.def() else {
                continue;
            };
            if let Some(Lat::Const(c)) = analysis.values.get(&d) {
                let fresh = super::eval::const_inst(d, *c);
                if *inst != fresh {
                    *inst = fresh;
                    changed = true;
                }
            }
        }
        changed |= fold_branch(&mut b.terminator, analysis);
    }
    if cfg::remove_unreachable_blocks(f) > 0 {
        changed = true;
    }
    changed |= merge_jump_chains(f);
    changed
}

/// A branch on a constant condition or with two equal targets becomes a jump
/// to the taken target; the condition itself stays behind for DCE.
fn fold_branch(terminator: &mut LirTerminator, analysis: &Analysis) -> bool {
    let mut taken: Option<usize> = None;
    if let LirTerminator::Branch {
        cond,
        if_true,
        if_false,
    } = terminator
    {
        taken = match analysis.get(*cond) {
            Lat::Const(Const::Bool(true)) => Some(*if_true),
            Lat::Const(Const::Bool(false)) => Some(*if_false),
            _ => (*if_true == *if_false).then_some(*if_true),
        };
    }
    match taken {
        Some(target) => {
            *terminator = LirTerminator::Jump(target);
            true
        }
        None => false,
    }
}

/// Collapses `jump -> single-predecessor block` chains to a fixpoint so the
/// folded control flow leaves no empty relay blocks. Semantics preserving:
/// the merged block has no phis and its lone predecessor dominates it.
fn merge_jump_chains(f: &mut LirFunction) -> bool {
    let mut changed = false;
    while merge_one(f) {
        changed = true;
    }
    changed
}

fn merge_one(f: &mut LirFunction) -> bool {
    let preds = pred_counts(f);
    for i in 0..f.blocks.len() {
        let LirTerminator::Jump(target) = f.blocks[i].terminator else {
            continue;
        };
        // Never merge the entry, a self-loop, or a block with other comers.
        if target == f.blocks[i].id || target == f.entry || preds.get(&target) != Some(&1) {
            continue;
        }
        let Some(t) = cfg::block_index(f, target) else {
            continue;
        };
        if f.blocks[t]
            .insts
            .iter()
            .any(|inst| matches!(inst, LirInst::Phi { .. }))
        {
            continue;
        }
        // Capture the predecessor's id first: removing the target shifts the
        // block vector under us.
        let pred_id = f.blocks[i].id;
        let insts = std::mem::take(&mut f.blocks[t].insts);
        f.blocks[i].terminator = f.blocks[t].terminator.clone();
        f.blocks[i].insts.extend(insts);
        f.blocks.remove(t);
        retarget_phis(f, target, pred_id);
        return true;
    }
    false
}

/// After merging `target` into `pred`, every phi that named `target` as its
/// predecessor names `pred`; `pred` dominates `target`, so availability holds.
fn retarget_phis(f: &mut LirFunction, target: usize, pred: usize) {
    for b in &mut f.blocks {
        for inst in &mut b.insts {
            if let LirInst::Phi { incomings, .. } = inst {
                for (p, _) in incomings.iter_mut() {
                    if *p == target {
                        *p = pred;
                    }
                }
                incomings.dedup();
            }
        }
    }
}

/// Distinct predecessor block per jump target.
fn pred_counts(f: &LirFunction) -> BTreeMap<usize, usize> {
    let mut preds: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for b in &f.blocks {
        let mut seen = BTreeSet::new();
        let targets = match &b.terminator {
            LirTerminator::Jump(t) => vec![*t],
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
        };
        for t in targets {
            if seen.insert(t) {
                preds.entry(t).or_default().insert(b.id);
            }
        }
    }
    preds.into_iter().map(|(k, v)| (k, v.len())).collect()
}

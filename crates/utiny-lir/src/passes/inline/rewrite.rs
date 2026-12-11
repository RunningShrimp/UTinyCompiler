//! The mechanics of inlining one call: splitting the caller block, splicing
//! in the cloned callee, and building the continuation block that joins the
//! callee's returns.

use std::collections::BTreeSet;

use super::clone::clone_callee;
use crate::passes::cfg;
use crate::{LirBlock, LirFunction, LirInst, LirTerminator, LirType, Reg};

/// A call site: indices into the module, the caller block and its instruction
/// list.
pub(super) struct Site {
    pub func: usize,
    pub block: usize,
    pub inst: usize,
}

/// The first call site of an inlinable module function, with the callee's
/// index in `module`.
pub(super) fn next_site(
    module: &[LirFunction],
    inlinable: &BTreeSet<String>,
) -> Option<(Site, usize)> {
    for (fi, f) in module.iter().enumerate() {
        for (bi, b) in f.blocks.iter().enumerate() {
            for (ii, inst) in b.insts.iter().enumerate() {
                let LirInst::Call { callee, .. } = inst else {
                    continue;
                };
                if !inlinable.contains(callee) {
                    continue;
                }
                let Some(ci) = module.iter().position(|g| g.name == *callee) else {
                    continue;
                };
                if super::Inline::call_is_candidate(f, &module[ci], inst) {
                    return Some((
                        Site {
                            func: fi,
                            block: bi,
                            inst: ii,
                        },
                        ci,
                    ));
                }
            }
        }
    }
    None
}

/// Inlines `module[callee_idx]` at `site`. The site comes straight from
/// [`next_site`] on the same module state, so the indices are current.
pub(super) fn apply(module: &mut [LirFunction], site: &Site, callee_idx: usize) {
    if site.func == callee_idx {
        return; // a self-call is recursive and never a candidate
    }
    let (caller, callee) = split_module(module, site.func, callee_idx);
    let call = caller.blocks[site.block].insts[site.inst].clone();
    let LirInst::Call { dst, ty, args, .. } = call else {
        return;
    };
    rewrite_site(caller, callee, dst, ty, &args, site.block, site.inst);
}

/// Two distinct indices of `module` as one mutable and one shared borrow.
fn split_module(
    module: &mut [LirFunction],
    caller_idx: usize,
    callee_idx: usize,
) -> (&mut LirFunction, &LirFunction) {
    if caller_idx < callee_idx {
        let (head, tail) = module.split_at_mut(callee_idx);
        (&mut head[caller_idx], &tail[0])
    } else {
        let (head, tail) = module.split_at_mut(caller_idx);
        (&mut tail[0], &head[callee_idx])
    }
}

fn rewrite_site(
    f: &mut LirFunction,
    g: &LirFunction,
    dst: Option<Reg>,
    ty: Option<LirType>,
    args: &[Reg],
    block_idx: usize,
    call_idx: usize,
) {
    let Some((cont, entry_id, mut clone)) = clone_callee(f, g, args) else {
        return;
    };
    let old_id = f.blocks[block_idx].id;
    let returning = plan_returns(&mut clone, entry_id, old_id, cont);
    let Some(entry) = take_entry(&mut clone, entry_id) else {
        return;
    };

    // Split: the caller block keeps its prefix plus the clone entry and ends
    // with the entry's terminator; the call instruction disappears.
    let b = &mut f.blocks[block_idx];
    let orig_term = std::mem::replace(&mut b.terminator, LirTerminator::Unreachable);
    let targets = cfg::terminator_targets(&orig_term);
    let mut suffix = b.insts.split_off(call_idx + 1);
    b.insts.truncate(call_idx);
    b.insts.extend(entry.insts);
    b.terminator = entry.terminator;

    // The continuation holds the caller suffix, joined by the result phi.
    if let (Some(d), Some(t)) = (dst, ty) {
        let incomings = returning
            .iter()
            .filter_map(|(id, r)| r.map(|r| (*id, r)))
            .collect();
        suffix.insert(
            0,
            LirInst::Phi {
                dst: d,
                ty: t,
                incomings,
            },
        );
    }
    f.blocks.push(LirBlock {
        id: cont,
        insts: suffix,
        terminator: orig_term,
        source: None,
    });
    f.blocks.extend(clone);

    // Phis that read the end of the caller block now read the continuation.
    retarget_phis(f, &targets, old_id, cont);
}

/// Turns every clone `Return` into a jump to `cont` and records who returns
/// what. The entry's instructions end up inside the caller block itself, so a
/// return from there is recorded as coming from the caller block.
fn plan_returns(
    clone: &mut [LirBlock],
    entry_id: usize,
    old_id: usize,
    cont: usize,
) -> Vec<(usize, Option<Reg>)> {
    let mut returning = Vec::new();
    for cb in clone.iter_mut() {
        if let LirTerminator::Return(regs) = cb.terminator.clone() {
            let from = if cb.id == entry_id { old_id } else { cb.id };
            returning.push((from, regs.first().copied()));
            cb.terminator = LirTerminator::Jump(cont);
        }
    }
    returning
}

/// Removes the entry from `clone`: its instructions move into the caller
/// block. `None` when the callee lacks its entry block, which verified IR
/// never has.
fn take_entry(clone: &mut Vec<LirBlock>, entry_id: usize) -> Option<LirBlock> {
    let pos = clone.iter().position(|b| b.id == entry_id)?;
    Some(clone.swap_remove(pos))
}

/// Phis that read the end of the caller block now read the continuation.
fn retarget_phis(f: &mut LirFunction, targets: &[usize], old_id: usize, cont: usize) {
    for target in targets {
        let Some(tb) = f.blocks.iter_mut().find(|b| b.id == *target) else {
            continue;
        };
        for inst in &mut tb.insts {
            if let LirInst::Phi { incomings, .. } = inst {
                for (pred, _) in incomings.iter_mut() {
                    if *pred == old_id {
                        *pred = cont;
                    }
                }
            }
        }
    }
}

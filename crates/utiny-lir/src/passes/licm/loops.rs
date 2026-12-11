//! Natural-loop discovery and preheader construction for LICM.

use std::collections::{BTreeMap, BTreeSet};

use super::cfg::{self, Cfg};
use crate::{LirBlock, LirFunction, LirInst, LirTerminator, Reg};

/// One natural loop: its header plus every block that reaches a back-edge
/// tail without passing through the header.
#[derive(Debug, Clone)]
pub struct Loop {
    pub header: usize,
    pub blocks: BTreeSet<usize>,
}

/// Every natural loop, keyed by header; several back edges into the same
/// header merge into one loop.
pub fn find_loops(cfg: &Cfg) -> Vec<Loop> {
    let mut loops: BTreeMap<usize, Loop> = BTreeMap::new();
    for &tail in &cfg.rpo {
        let succs = cfg.succs.get(&tail).cloned().unwrap_or_default();
        for target in succs {
            if !cfg.dominates(target, tail) {
                continue;
            }
            let lp = loops.entry(target).or_insert_with(|| Loop {
                header: target,
                blocks: BTreeSet::from([target]),
            });
            collect_body(cfg, tail, &mut lp.blocks);
        }
    }
    loops.into_values().collect()
}

/// The loop body: everything that reaches `tail` without going through the
/// header, found by walking predecessors backwards and never expanding the
/// header (which is already in `blocks`).
fn collect_body(cfg: &Cfg, tail: usize, blocks: &mut BTreeSet<usize>) {
    let mut work = vec![tail];
    while let Some(id) = work.pop() {
        if !blocks.insert(id) {
            continue;
        }
        for p in cfg.preds.get(&id).cloned().unwrap_or_default() {
            if !blocks.contains(&p) {
                work.push(p);
            }
        }
    }
}

/// The loop preheader: the single outside predecessor when it jumps
/// unconditionally into the header, otherwise a fresh block between every
/// outside predecessor and the header. Returns the preheader id and whether
/// a fresh block was created, or `None` when no dominating preheader can
/// exist or the header phis cannot be retargeted safely.
pub fn prepare_preheader(f: &mut LirFunction, cfg: &Cfg, lp: &Loop) -> Option<(usize, bool)> {
    let outside: Vec<usize> = cfg
        .preds
        .get(&lp.header)?
        .iter()
        .copied()
        .filter(|p| !lp.blocks.contains(p))
        .collect();
    if outside.is_empty() {
        // The header takes no edge from outside the loop (it is the entry);
        // nothing inserted before it would dominate the loop.
        return None;
    }
    if let [only] = outside.as_slice() {
        let jumps = cfg::block_of(f, *only)
            .is_some_and(|b| matches!(&b.terminator, LirTerminator::Jump(t) if *t == lp.header));
        if jumps {
            return Some((*only, false));
        }
    }
    if !phis_cover_outside(f, lp, &outside) {
        return None;
    }
    Some((create_preheader(f, lp, &outside), true))
}

/// Every header phi that reads an outside predecessor must have one incoming
/// per outside predecessor; otherwise the retargeting would need a value
/// that does not exist, and LICM leaves the loop untouched.
fn phis_cover_outside(f: &LirFunction, lp: &Loop, outside: &[usize]) -> bool {
    let Some(header) = cfg::block_of(f, lp.header) else {
        return false;
    };
    for inst in &header.insts {
        let LirInst::Phi { incomings, .. } = inst else {
            continue;
        };
        if !incomings.iter().any(|(p, _)| !lp.blocks.contains(p)) {
            continue;
        }
        if outside
            .iter()
            .any(|pred| !incomings.iter().any(|(p, _)| p == pred))
        {
            return false;
        }
    }
    true
}

/// Inserts a fresh block between every outside predecessor and the header
/// and retargets the header phis so each keeps one incoming per edge.
fn create_preheader(f: &mut LirFunction, lp: &Loop, outside: &[usize]) -> usize {
    let id = cfg::fresh_block_id(f);
    f.blocks.push(LirBlock {
        id,
        insts: Vec::new(),
        terminator: LirTerminator::Jump(lp.header),
        source: None,
    });
    for block in &mut f.blocks {
        if !outside.contains(&block.id) {
            continue;
        }
        cfg::map_terminator_targets(&mut block.terminator, &mut |t| {
            if t == lp.header { id } else { t }
        });
    }
    retarget_header_phis(f, lp, id);
    id
}

/// Rewires every header phi: its outside incomings move onto the preheader.
/// When the outside predecessors disagree on the value, a fresh phi in the
/// preheader merges them first.
fn retarget_header_phis(f: &mut LirFunction, lp: &Loop, preheader: usize) {
    let Some(header_bi) = cfg::block_index(f, lp.header) else {
        return;
    };
    let (plans, merged_phis) = plan_phi_rewire(f, header_bi, lp, preheader);
    for (idx, inst) in plans {
        f.blocks[header_bi].insts[idx] = inst;
    }
    let Some(pre_bi) = cfg::block_index(f, preheader) else {
        return;
    };
    // The merging phis come first: nothing else lives in a fresh preheader.
    let mut insts = std::mem::take(&mut f.blocks[pre_bi].insts);
    insts.splice(0..0, merged_phis);
    f.blocks[pre_bi].insts = insts;
}

/// Plans the header phi rewiring: for each phi with outside incomings, the
/// replacement instruction and, when the outside predecessors disagree on the
/// value, the fresh preheader phi that merges them. `fresh_reg` sees the
/// function before the new phis are inserted, so registers are handed out
/// beyond everything defined so far.
fn plan_phi_rewire(
    f: &LirFunction,
    header_bi: usize,
    lp: &Loop,
    preheader: usize,
) -> (Vec<(usize, LirInst)>, Vec<LirInst>) {
    let mut next = cfg::fresh_reg(f).0;
    let mut plans: Vec<(usize, LirInst)> = Vec::new();
    let mut merged_phis: Vec<LirInst> = Vec::new();
    for (idx, inst) in f.blocks[header_bi].insts.iter().enumerate() {
        let LirInst::Phi { dst, ty, incomings } = inst else {
            continue;
        };
        let outside: Vec<(usize, Reg)> = incomings
            .iter()
            .copied()
            .filter(|(p, _)| !lp.blocks.contains(p))
            .collect();
        if outside.is_empty() {
            continue;
        }
        let inside: Vec<(usize, Reg)> = incomings
            .iter()
            .copied()
            .filter(|(p, _)| lp.blocks.contains(p))
            .collect();
        let merged = if outside.iter().all(|(_, r)| *r == outside[0].1) {
            outside[0].1
        } else {
            let reg = Reg(next);
            next += 1;
            merged_phis.push(LirInst::Phi {
                dst: reg,
                ty: *ty,
                incomings: outside.clone(),
            });
            reg
        };
        let mut rewired = inside;
        rewired.push((preheader, merged));
        plans.push((
            idx,
            LirInst::Phi {
                dst: *dst,
                ty: *ty,
                incomings: rewired,
            },
        ));
    }
    (plans, merged_phis)
}

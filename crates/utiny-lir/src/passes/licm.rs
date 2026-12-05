//! LICM, loop-invariant code motion (ADR-018): hoists loop-invariant
//! expressions that cannot fault out of the loop body.

mod loops;

use std::collections::BTreeMap;

use utiny_core::diagnostic::DiagnosticResult;

use super::{LirPass, cfg, cfg::Cfg};
use crate::{LirFunction, LirInst, Reg};
use loops::{Loop, find_loops, prepare_preheader};

#[derive(Debug, Clone, Copy, Default)]
pub struct Licm;

impl Licm {
    pub fn new() -> Self {
        Self
    }

    /// Rewrites `f` in place; returns whether anything changed.
    pub fn run_on_function(f: &mut LirFunction) -> bool {
        let mut changed = false;
        // Creating a preheader rewires edges, so loop discovery restarts
        // after one; hoisting itself leaves the CFG alone.
        loop {
            let cfg = Cfg::build(f);
            let mut candidates = find_loops(&cfg);
            candidates.sort_by_key(|lp| lp.blocks.len()); // inner loops first
            let mut rewired = false;
            for lp in &candidates {
                let defs = def_sites(f);
                if !has_hoistable(f, &defs, lp) {
                    continue;
                }
                let Some((preheader, created)) = prepare_preheader(f, &cfg, lp) else {
                    continue;
                };
                rewired |= created;
                changed |= hoist_invariants(f, &cfg, lp, preheader);
                if rewired {
                    break;
                }
            }
            if !rewired {
                return changed;
            }
        }
    }
}

impl LirPass for Licm {
    fn name(&self) -> &'static str {
        "licm"
    }

    fn run(&mut self, module: &mut Vec<LirFunction>) -> DiagnosticResult<bool> {
        Ok(module
            .iter_mut()
            .map(Self::run_on_function)
            .fold(false, |a, b| a | b))
    }
}

/// Whether at least one instruction of the loop is hoistable right now; it
/// decides whether building a preheader is worth the rewiring at all.
fn has_hoistable(f: &LirFunction, defs: &BTreeMap<Reg, usize>, lp: &Loop) -> bool {
    for block in &f.blocks {
        if !lp.blocks.contains(&block.id) {
            continue;
        }
        for inst in &block.insts {
            if hoistable(inst, lp, defs) {
                return true;
            }
        }
    }
    false
}

/// Hoists every invariant instruction of `lp` to the end of `preheader`,
/// iterating until stable: an instruction whose operands are hoisted in one
/// round becomes hoistable in the next.
fn hoist_invariants(f: &mut LirFunction, cfg: &Cfg, lp: &Loop, preheader: usize) -> bool {
    let order: Vec<usize> = cfg
        .rpo
        .iter()
        .copied()
        .filter(|b| lp.blocks.contains(b))
        .collect();
    let mut defs = def_sites(f);
    let mut changed = false;
    loop {
        let mut round = false;
        for id in &order {
            round |= hoist_block(f, *id, lp, preheader, &mut defs);
        }
        if !round {
            return changed;
        }
        changed = true;
    }
}

fn hoist_block(
    f: &mut LirFunction,
    block: usize,
    lp: &Loop,
    preheader: usize,
    defs: &mut BTreeMap<Reg, usize>,
) -> bool {
    let Some(bi) = cfg::block_index(f, block) else {
        return false;
    };
    let Some(pre) = cfg::block_index(f, preheader) else {
        return false;
    };
    let mut changed = false;
    let mut i = 0;
    while i < f.blocks[bi].insts.len() {
        let inst = f.blocks[bi].insts[i].clone();
        if hoistable(&inst, lp, defs) {
            let moved = f.blocks[bi].insts.remove(i);
            let def = moved.def();
            f.blocks[pre].insts.push(moved);
            if let Some(d) = def {
                defs.insert(d, preheader);
            }
            changed = true;
        } else {
            i += 1;
        }
    }
    changed
}

/// Hoistable: a pure, non-trapping non-phi whose operands are all defined
/// outside the loop or by an already hoisted instruction.
fn hoistable(inst: &LirInst, lp: &Loop, defs: &BTreeMap<Reg, usize>) -> bool {
    if !is_pure(inst) || cfg::may_trap(inst) {
        return false;
    }
    inst.uses()
        .iter()
        .all(|r| defs.get(r).is_some_and(|b| !lp.blocks.contains(b)))
}

/// The instruction kinds LICM may move. Loads, stores, calls, allocas and
/// phis never leave their block, trapping or not.
fn is_pure(inst: &LirInst) -> bool {
    matches!(
        inst,
        LirInst::ConstInt { .. }
            | LirInst::ConstBool { .. }
            | LirInst::ConstFloat { .. }
            | LirInst::BinOp { .. }
            | LirInst::UnOp { .. }
            | LirInst::Cmp { .. }
            | LirInst::Cast { .. }
            | LirInst::Gep { .. }
            | LirInst::PtrDiff { .. }
    )
}

/// Which block defines each register; parameters count as entry definitions.
fn def_sites(f: &LirFunction) -> BTreeMap<Reg, usize> {
    let mut defs: BTreeMap<Reg, usize> = BTreeMap::new();
    for (i, _) in f.params.iter().enumerate() {
        defs.insert(Reg(i as u32), f.entry);
    }
    for block in &f.blocks {
        for inst in &block.insts {
            if let Some(d) = inst.def() {
                defs.insert(d, block.id);
            }
        }
    }
    defs
}

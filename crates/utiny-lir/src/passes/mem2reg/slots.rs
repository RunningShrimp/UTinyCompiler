//! Slot candidates for mem2reg: which `Alloca`s have nothing but fixed-type
//! `Load`/`Store` uses, and the fresh-register helper this pass uses.

use std::collections::{BTreeMap, BTreeSet};

use super::super::cfg::Cfg;
use super::SlotInfo;
use crate::{LirFunction, LirInst, LirTerminator, LirType, Reg};

/// A fresh register no parameter, definition, use or terminator operand holds:
/// the smallest unused id at or above the parameter range. `cfg::fresh_reg`
/// does the same job (largest used id plus one); either way the id is free.
pub(super) fn fresh_reg(f: &LirFunction) -> Reg {
    let mut used: BTreeSet<u32> = (0..f.params.len() as u32).collect();
    for b in &f.blocks {
        for inst in &b.insts {
            if let Some(d) = inst.def() {
                used.insert(d.0);
            }
            for u in inst.uses() {
                used.insert(u.0);
            }
        }
        if let LirTerminator::Branch { cond, .. } = &b.terminator {
            used.insert(cond.0);
        }
        if let LirTerminator::Return(regs) = &b.terminator {
            for r in regs {
                used.insert(r.0);
            }
        }
    }
    // Smallest unused id at or above the parameter range.
    let mut next = f.params.len() as u32;
    for &u in &used {
        if u < next {
            continue;
        }
        if u == next {
            next = u.saturating_add(1);
        } else {
            break;
        }
    }
    Reg(next)
}

/// Every register a terminator reads.
pub(super) fn terminator_uses(t: &LirTerminator) -> Vec<Reg> {
    match t {
        LirTerminator::Branch { cond, .. } => vec![*cond],
        LirTerminator::Return(regs) => regs.clone(),
        LirTerminator::Jump(_)
        | LirTerminator::AsmGoto { .. }
        | LirTerminator::Trap { .. }
        | LirTerminator::Unreachable => Vec::new(),
    }
}

/// What a walk over every use learned about the slots of a function.
#[derive(Default)]
struct UseScan {
    /// The one type each slot is read or written with.
    mem_tys: BTreeMap<Reg, LirType>,
    /// The slots with any use that is not a `Load`/`Store` address: they escape.
    bad: BTreeSet<Reg>,
    /// The blocks each slot is used in.
    use_blocks: BTreeMap<Reg, BTreeSet<usize>>,
}

/// Collects the slots whose every use is a `Load`/`Store` address with one
/// fixed type, and whose uses all sit in blocks dominated by the `Alloca`.
pub(super) fn promotable_slots(f: &LirFunction, cfg: &Cfg) -> Vec<SlotInfo> {
    // A loop back to the entry block would push phis into the entry, where no
    // incoming exists on function entry; lowered code never loops there, so
    // such functions are left untouched.
    if cfg.preds.get(&f.entry).is_some_and(|p| p.len() > 1) {
        return Vec::new();
    }
    let def_block = definition_blocks(f);
    if def_block.is_empty() {
        return Vec::new();
    }
    let scan = scan_uses(f, &def_block);
    def_block
        .into_iter()
        .filter(|(slot, def_block)| {
            !scan.bad.contains(slot) && uses_dominated(scan.use_blocks.get(slot), *def_block, cfg)
        })
        .map(|(slot, _)| SlotInfo {
            slot,
            // A slot with no memory use at all still loses its `Alloca`; its
            // type only feeds the zero seed, which the pruning removes unused.
            ty: scan.mem_tys.get(&slot).copied().unwrap_or(LirType::I32),
        })
        .collect()
}

/// The block each `Alloca` of `f` sits in.
fn definition_blocks(f: &LirFunction) -> BTreeMap<Reg, usize> {
    let mut def_block = BTreeMap::new();
    for b in &f.blocks {
        for inst in &b.insts {
            if let LirInst::Alloca { dst, .. } = inst {
                def_block.insert(*dst, b.id);
            }
        }
    }
    def_block
}

/// Walks every instruction and terminator of `f` and notes each use of a slot.
fn scan_uses(f: &LirFunction, def_block: &BTreeMap<Reg, usize>) -> UseScan {
    let mut scan = UseScan::default();
    for b in &f.blocks {
        for inst in &b.insts {
            match inst {
                LirInst::Load { ty, addr, .. } => {
                    note_mem_use(
                        &mut scan.mem_tys,
                        &mut scan.bad,
                        &mut scan.use_blocks,
                        *addr,
                        *ty,
                        b.id,
                    );
                }
                LirInst::Store { ty, addr, src } => {
                    // A slot pointer stored into memory escapes the slot.
                    if def_block.contains_key(src) {
                        scan.bad.insert(*src);
                    }
                    note_mem_use(
                        &mut scan.mem_tys,
                        &mut scan.bad,
                        &mut scan.use_blocks,
                        *addr,
                        *ty,
                        b.id,
                    );
                }
                other => {
                    for u in other.uses() {
                        if def_block.contains_key(&u) {
                            scan.bad.insert(u);
                        }
                    }
                }
            }
        }
        for u in terminator_uses(&b.terminator) {
            if def_block.contains_key(&u) {
                scan.bad.insert(u);
            }
        }
    }
    scan
}

/// Records a `Load`/`Store` address use of a slot with its type; two different
/// types disqualify the slot.
fn note_mem_use(
    mem_tys: &mut BTreeMap<Reg, LirType>,
    bad: &mut BTreeSet<Reg>,
    use_blocks: &mut BTreeMap<Reg, BTreeSet<usize>>,
    slot: Reg,
    ty: LirType,
    block: usize,
) {
    match mem_tys.get(&slot).copied() {
        Some(t) if t == ty => {}
        Some(_) => {
            bad.insert(slot);
            return;
        }
        None => {
            mem_tys.insert(slot, ty);
        }
    }
    use_blocks.entry(slot).or_default().insert(block);
}

/// Every use block must be dominated by the `Alloca` block, or renaming would
/// meet the slot before its definition.
fn uses_dominated(use_blocks: Option<&BTreeSet<usize>>, def_block: usize, cfg: &Cfg) -> bool {
    match use_blocks {
        None => true,
        Some(blocks) => blocks.iter().all(|b| cfg.dominates(def_block, *b)),
    }
}

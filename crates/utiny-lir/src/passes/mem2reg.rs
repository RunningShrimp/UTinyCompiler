//! mem2reg (ADR-018): promotes stack slots to SSA values.

mod cleanup;
mod rename;
mod slots;

use std::collections::{BTreeMap, BTreeSet};

use utiny_core::diagnostic::DiagnosticResult;

use super::LirPass;
use super::cfg::{self, Cfg};
use crate::{LirDynLiteral, LirFunction, LirInst, LirType, Reg};

/// One promotable slot: `dst` of an `Alloca` whose every use reads or writes
/// it with one fixed scalar type.
#[derive(Debug, Clone, Copy)]
pub(super) struct SlotInfo {
    slot: Reg,
    ty: LirType,
}

/// Replaces the `alloca`/`store`/`load` chains of scalar slots with SSA values
/// and phis.
#[derive(Debug, Clone, Copy, Default)]
pub struct Mem2Reg;

impl Mem2Reg {
    pub fn new() -> Self {
        Self
    }

    /// Rewrites `f` in place; returns whether anything changed.
    pub fn run_on_function(f: &mut LirFunction) -> bool {
        // An unreachable block may still reference a slot this pass removes.
        let mut changed = cfg::remove_unreachable_blocks(f) > 0;
        let cfg = Cfg::build(f);
        let slots = slots::promotable_slots(f, &cfg);
        if slots.is_empty() {
            return changed;
        }
        let slot_ty: BTreeMap<Reg, LirType> = slots.iter().map(|s| (s.slot, s.ty)).collect();
        let phis = place_phis(f, &cfg, &slots);
        let zeros = insert_zero_consts(f, &slot_ty);
        let (rewrote, consumed_loads) = rename::rename(f, &cfg, &slot_ty, &phis, &zeros);
        changed |= rewrote;
        changed |= cleanup::cleanup(f, &slots, &zeros, &consumed_loads);
        changed
    }
}

impl LirPass for Mem2Reg {
    fn name(&self) -> &'static str {
        "mem2reg"
    }

    fn run(&mut self, module: &mut Vec<LirFunction>) -> DiagnosticResult<bool> {
        Ok(module
            .iter_mut()
            .map(Self::run_on_function)
            .fold(false, |a, b| a | b))
    }
}

/// Places a phi for each slot at the iterated dominance frontier of the blocks
/// that store to it; returns `(slot, block) -> phi destination`.
fn place_phis(f: &mut LirFunction, cfg: &Cfg, slots: &[SlotInfo]) -> BTreeMap<(Reg, usize), Reg> {
    let mut phis: BTreeMap<(Reg, usize), Reg> = BTreeMap::new();
    for s in slots {
        let mut worklist: Vec<usize> = store_blocks(f, s.slot);
        let mut queued: BTreeSet<usize> = worklist.iter().copied().collect();
        while let Some(block) = worklist.pop() {
            for &front in cfg.frontiers.get(&block).into_iter().flatten() {
                if phis.contains_key(&(s.slot, front)) {
                    continue;
                }
                // Reuse the block's first load of the slot as the phi
                // destination when there is one: the phi then takes over the
                // load's SSA name (and position, moved to the block top).
                let dst = first_load_of(f, s.slot, front).unwrap_or_else(|| slots::fresh_reg(f));
                insert_phi(f, front, dst, s.ty);
                phis.insert((s.slot, front), dst);
                if queued.insert(front) {
                    worklist.push(front);
                }
            }
        }
    }
    phis
}

/// The destination of the first `Load` of `slot` in `block`, if any.
fn first_load_of(f: &LirFunction, slot: Reg, block: usize) -> Option<Reg> {
    let b = cfg::block_of(f, block)?;
    b.insts.iter().find_map(|i| match i {
        LirInst::Load { dst, addr, .. } if *addr == slot => Some(*dst),
        _ => None,
    })
}

fn store_blocks(f: &LirFunction, slot: Reg) -> Vec<usize> {
    f.blocks
        .iter()
        .filter(|b| {
            b.insts
                .iter()
                .any(|i| matches!(i, LirInst::Store { addr, .. } if *addr == slot))
        })
        .map(|b| b.id)
        .collect()
}

/// Inserts an empty phi at the top of `block`, after any phis already there.
fn insert_phi(f: &mut LirFunction, block: usize, dst: Reg, ty: LirType) {
    let Some(i) = cfg::block_index(f, block) else {
        return;
    };
    let first_non_phi = f.blocks[i]
        .insts
        .iter()
        .position(|i| !matches!(i, LirInst::Phi { .. }))
        .unwrap_or(f.blocks[i].insts.len());
    f.blocks[i].insts.insert(
        first_non_phi,
        LirInst::Phi {
            dst,
            ty,
            incomings: Vec::new(),
        },
    );
}

/// Seeds every slot with the zero a fresh VM stack slot contains. The seed
/// lives in the entry block, which dominates every use.
fn insert_zero_consts(f: &mut LirFunction, slot_ty: &BTreeMap<Reg, LirType>) -> BTreeMap<Reg, Reg> {
    let mut zeros = BTreeMap::new();
    let Some(entry) = cfg::block_index(f, f.entry) else {
        return zeros;
    };
    for (slot, ty) in slot_ty {
        let z = slots::fresh_reg(f);
        f.blocks[entry].insts.insert(0, zero_const(z, *ty));
        zeros.insert(*slot, z);
    }
    zeros
}

fn zero_const(dst: Reg, ty: LirType) -> LirInst {
    match ty {
        LirType::Bool => LirInst::ConstBool { dst, value: false },
        LirType::F32 | LirType::F64 => LirInst::ConstFloat { dst, ty, bits: 0 },
        // A fresh Dyn slot holds a null dynamic value.
        LirType::Dyn => LirInst::ConstDyn {
            dst,
            lit: LirDynLiteral::Null,
        },
        // Integers and Ptr (a null pointer is a zero ConstInt).
        _ => LirInst::ConstInt { dst, ty, bits: 0 },
    }
}

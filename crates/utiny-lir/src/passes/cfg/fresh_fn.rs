//! Fresh register/block id allocation and per-register type extraction,
//! shared by the CFG rewriting passes.

use std::collections::BTreeMap;

use crate::{LirFunction, LirTerminator, LirType, Reg};

/// A register id that no parameter, definition, use or terminator holds yet.
pub fn fresh_reg(f: &LirFunction) -> Reg {
    let mut next = f.params.len() as u32;
    let mut see = |r: &Reg| next = next.max(r.0.saturating_add(1));
    for b in &f.blocks {
        for inst in &b.insts {
            if let Some(d) = inst.def() {
                see(&d);
            }
            for u in inst.uses() {
                see(&u);
            }
        }
        if let LirTerminator::Branch { cond, .. } = &b.terminator {
            see(cond);
        }
        if let LirTerminator::Return(regs) = &b.terminator {
            for r in regs {
                see(r);
            }
        }
    }
    Reg(next)
}

/// A block id the function does not use yet.
pub fn fresh_block_id(f: &LirFunction) -> usize {
    f.blocks.iter().map(|b| b.id + 1).max().unwrap_or(0)
}

/// The type of every defined register, parameters included.
pub fn value_types(f: &LirFunction) -> BTreeMap<Reg, LirType> {
    let mut types = BTreeMap::new();
    for (i, ty) in f.params.iter().enumerate() {
        types.insert(Reg(i as u32), *ty);
    }
    for b in &f.blocks {
        for inst in &b.insts {
            if let (Some(d), Some(t)) = (inst.def(), inst.result_ty()) {
                types.insert(d, t);
            }
        }
    }
    types
}

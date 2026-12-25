//! Cloning a callee body with fresh register and block ids.

use std::collections::{BTreeMap, BTreeSet};

use super::clone_ops::{def_slot, map_operands, rn};
use crate::passes::cfg;
use crate::{LirBlock, LirFunction, LirTerminator, Reg};

/// The continuation block id, the mapped entry block id, and the whole callee
/// cloned with fresh register and block ids above everything the caller uses.
/// `None` on an IR shape verified IR never has: duplicate callee block ids, a
/// reference to something the callee does not define, or absurd register ids.
pub(super) fn clone_callee(
    f: &LirFunction,
    g: &LirFunction,
    args: &[Reg],
) -> Option<(usize, usize, Vec<LirBlock>)> {
    let (cont, blocks) = fresh_block_map(f, g)?;
    let base = cfg::fresh_reg(f).0;
    if u64::from(base) + u64::from(max_reg(g)) > u64::from(u32::MAX) {
        return None; // absurd register ids: leave the call alone
    }
    let regs = rename_table(g, args, base);
    let mut clone = Vec::with_capacity(g.blocks.len());
    for b in &g.blocks {
        clone.push(clone_block(b, &regs, &blocks)?);
    }
    Some((cont, *blocks.get(&g.entry)?, clone))
}

/// The continuation block id plus the callee block ids mapped to fresh ones
/// above every id the caller uses. `None` when the callee has duplicate block
/// ids, which verified IR never has.
fn fresh_block_map(f: &LirFunction, g: &LirFunction) -> Option<(usize, BTreeMap<usize, usize>)> {
    let cont = cfg::fresh_block_id(f);
    let mut map = BTreeMap::new();
    for (i, b) in g.blocks.iter().enumerate() {
        if map.insert(b.id, cont + 1 + i).is_some() {
            return None;
        }
    }
    Some((cont, map))
}

/// Fresh ids for every callee register (parameters read the call arguments).
fn rename_table(g: &LirFunction, args: &[Reg], base: u32) -> BTreeMap<Reg, Reg> {
    let mut table: BTreeMap<Reg, Reg> = g
        .params
        .iter()
        .enumerate()
        .map(|(i, _)| (Reg(i as u32), args[i]))
        .collect();
    for r in all_regs(g) {
        table
            .entry(r)
            .or_insert_with(|| Reg(base.saturating_add(r.0)));
    }
    table
}

/// Every register the callee mentions: definitions, uses and terminators.
fn all_regs(g: &LirFunction) -> BTreeSet<Reg> {
    let mut regs: BTreeSet<Reg> = (0..g.params.len() as u32).map(Reg).collect();
    for b in &g.blocks {
        for inst in &b.insts {
            regs.extend(inst.uses());
            if let Some(d) = inst.def() {
                regs.insert(d);
            }
        }
        match &b.terminator {
            LirTerminator::Branch { cond, .. } => {
                regs.insert(*cond);
            }
            LirTerminator::Return(list) => {
                regs.extend(list.iter().copied());
            }
            LirTerminator::Jump(_)
            | LirTerminator::AsmGoto { .. }
            | LirTerminator::Trap { .. }
            | LirTerminator::Unreachable => {}
        }
    }
    regs
}

fn max_reg(g: &LirFunction) -> u32 {
    all_regs(g).iter().map(|r| r.0).max().unwrap_or(0)
}

/// A copy of `b` with every register and block reference renamed. `None` when
/// the block references something the callee does not define.
fn clone_block(
    b: &LirBlock,
    regs: &BTreeMap<Reg, Reg>,
    blocks: &BTreeMap<usize, usize>,
) -> Option<LirBlock> {
    let mut insts = Vec::with_capacity(b.insts.len());
    for inst in &b.insts {
        let mut copy = inst.clone();
        if let Some(d) = def_slot(&mut copy) {
            *d = rn(regs, *d);
        }
        if !map_operands(&mut copy, regs, blocks) {
            return None;
        }
        insts.push(copy);
    }
    let id = *blocks.get(&b.id)?;
    let terminator = match &b.terminator {
        LirTerminator::Jump(t) => LirTerminator::Jump(*blocks.get(t)?),
        LirTerminator::Branch {
            cond,
            if_true,
            if_false,
        } => LirTerminator::Branch {
            cond: rn(regs, *cond),
            if_true: *blocks.get(if_true)?,
            if_false: *blocks.get(if_false)?,
        },
        LirTerminator::Return(list) => {
            LirTerminator::Return(list.iter().map(|r| rn(regs, *r)).collect())
        }
        LirTerminator::AsmGoto {
            targets,
            labels,
            fallthrough,
        } => LirTerminator::AsmGoto {
            targets: targets
                .iter()
                .map(|t| blocks.get(t).copied())
                .collect::<Option<Vec<_>>>()?,
            labels: labels.clone(),
            fallthrough: *blocks.get(fallthrough)?,
        },
        LirTerminator::Trap { code } => LirTerminator::Trap { code: code.clone() },
        LirTerminator::Unreachable => LirTerminator::Unreachable,
    };
    Some(LirBlock {
        id,
        insts,
        terminator,
        source: None,
    })
}

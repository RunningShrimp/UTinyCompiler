//! Cloning a callee body with fresh register and block ids.

use std::collections::{BTreeMap, BTreeSet};

use crate::passes::cfg;
use crate::{LirBlock, LirFunction, LirInst, LirSelectCase, LirSpawnTarget, LirTerminator, Reg};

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
            LirTerminator::Jump(_) | LirTerminator::Trap { .. } | LirTerminator::Unreachable => {}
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

fn rn(regs: &BTreeMap<Reg, Reg>, r: Reg) -> Reg {
    regs.get(&r).copied().unwrap_or(r)
}

/// The register `inst` defines, if any.
fn def_slot(inst: &mut LirInst) -> Option<&mut Reg> {
    match inst {
        LirInst::ConstInt { dst, .. }
        | LirInst::ConstBool { dst, .. }
        | LirInst::ConstFloat { dst, .. }
        | LirInst::ConstDyn { dst, .. }
        | LirInst::ConstFunc { dst, .. }
        | LirInst::MakeClosure { dst, .. }
        | LirInst::Alloca { dst, .. }
        | LirInst::CellAddr { dst, .. }
        | LirInst::BinOp { dst, .. }
        | LirInst::UnOp { dst, .. }
        | LirInst::Cmp { dst, .. }
        | LirInst::Cast { dst, .. }
        | LirInst::Gep { dst, .. }
        | LirInst::PtrDiff { dst, .. }
        | LirInst::Load { dst, .. }
        | LirInst::Phi { dst, .. }
        | LirInst::DynBox { dst, .. }
        | LirInst::DynUnbox { dst, .. }
        | LirInst::DynUnary { dst, .. }
        | LirInst::DynBinary { dst, .. }
        | LirInst::Select { dst, .. }
        | LirInst::Str { dst, .. }
        | LirInst::VaArg { dst, .. }
        | LirInst::FrameAddr { dst, .. }
        | LirInst::ReturnAddr { dst, .. } => Some(dst),
        LirInst::Call { dst, .. }
        | LirInst::CallIndirect { dst, .. }
        | LirInst::DynContainer { dst, .. }
        | LirInst::Slice { dst, .. }
        | LirInst::Map { dst, .. }
        | LirInst::Interface { dst, .. }
        | LirInst::Chan { dst, .. }
        | LirInst::Exception { dst, .. } => dst.as_mut(),
        LirInst::Store { .. }
        | LirInst::Asm { .. }
        | LirInst::Spawn { .. }
        | LirInst::DeferPush { .. }
        | LirInst::DeferRun
        | LirInst::MarkVariadic
        | LirInst::VaStart { .. }
        | LirInst::VaEnd { .. }
        | LirInst::VaCopy { .. } => None,
    }
}

/// Renames every operand; phi incoming blocks are renamed too. Returns false
/// when a phi names a block outside `blocks`, which verified IR never has.
fn map_operands(
    inst: &mut LirInst,
    regs: &BTreeMap<Reg, Reg>,
    blocks: &BTreeMap<usize, usize>,
) -> bool {
    match inst {
        LirInst::CellAddr { .. } => {}
        LirInst::Alloca { count, .. } => *count = rn(regs, *count),
        LirInst::BinOp { lhs, rhs, .. }
        | LirInst::Cmp { lhs, rhs, .. }
        | LirInst::PtrDiff { lhs, rhs, .. } => {
            *lhs = rn(regs, *lhs);
            *rhs = rn(regs, *rhs);
        }
        LirInst::UnOp { src, .. } | LirInst::Cast { src, .. } => *src = rn(regs, *src),
        LirInst::Asm { operands, .. } => {
            for op in operands {
                op.reg = rn(regs, op.reg);
            }
        }
        LirInst::Gep { base, index, .. } => {
            *base = rn(regs, *base);
            *index = rn(regs, *index);
        }
        LirInst::Load { addr, .. } => *addr = rn(regs, *addr),
        LirInst::Store { addr, src, .. } => {
            *addr = rn(regs, *addr);
            *src = rn(regs, *src);
        }
        LirInst::Call { args, .. } => {
            for a in args {
                *a = rn(regs, *a);
            }
        }
        LirInst::MakeClosure { env, .. } => {
            if let Some(env) = env {
                *env = rn(regs, *env);
            }
        }
        LirInst::CallIndirect { callee, args, .. } => {
            *callee = rn(regs, *callee);
            for a in args {
                *a = rn(regs, *a);
            }
        }
        LirInst::Spawn { target, args } => {
            if let LirSpawnTarget::Indirect { callee, .. } = target {
                *callee = rn(regs, *callee);
            }
            for a in args {
                *a = rn(regs, *a);
            }
        }
        LirInst::Select { cases, .. } => {
            for case in cases {
                match case {
                    LirSelectCase::Send { chan, value, .. } => {
                        *chan = rn(regs, *chan);
                        *value = rn(regs, *value);
                    }
                    LirSelectCase::Recv { chan, dst, ok, .. } => {
                        *chan = rn(regs, *chan);
                        if let Some(r) = dst {
                            *r = rn(regs, *r);
                        }
                        if let Some(r) = ok {
                            *r = rn(regs, *r);
                        }
                    }
                }
            }
        }
        LirInst::DeferPush { thunk, .. } => *thunk = rn(regs, *thunk),
        LirInst::Phi { incomings, .. } => {
            for (pred, r) in incomings.iter_mut() {
                let Some(&mapped) = blocks.get(pred) else {
                    return false;
                };
                *pred = mapped;
                *r = rn(regs, *r);
            }
        }
        LirInst::DynBox { src, .. }
        | LirInst::DynUnbox { src, .. }
        | LirInst::DynUnary { src, .. } => *src = rn(regs, *src),
        LirInst::DynBinary { lhs, rhs, .. } => {
            *lhs = rn(regs, *lhs);
            *rhs = rn(regs, *rhs);
        }
        LirInst::DynContainer { args, .. }
        | LirInst::Slice { args, .. }
        | LirInst::Str { args, .. }
        | LirInst::Map { args, .. }
        | LirInst::Interface { args, .. }
        | LirInst::Chan { args, .. }
        | LirInst::Exception { args, .. } => {
            for a in args {
                *a = rn(regs, *a);
            }
        }
        LirInst::MarkVariadic | LirInst::FrameAddr { .. } | LirInst::ReturnAddr { .. } => {}
        LirInst::VaStart { ap, .. } | LirInst::VaEnd { ap } => *ap = rn(regs, *ap),
        LirInst::VaCopy { dst, src } => {
            *dst = rn(regs, *dst);
            *src = rn(regs, *src);
        }
        LirInst::VaArg { ap, .. } => *ap = rn(regs, *ap),
        LirInst::ConstInt { .. }
        | LirInst::ConstBool { .. }
        | LirInst::ConstFloat { .. }
        | LirInst::ConstDyn { .. }
        | LirInst::ConstFunc { .. }
        | LirInst::DeferRun => {}
    }
    true
}

//! Function-level rewriting on the CFG: fresh ids, register types, use
//! replacement, trap classification, and unreachable/guard removal.

use super::{Cfg, block_of};
use crate::{
    BinOpKind, CastKind, LirBlock, LirFunction, LirInst, LirSelectCase, LirSpawnTarget,
    LirTerminator, LirType, Reg, UnOpKind,
};

/// Replaces every read of `from` by `to`: instruction, phi and terminator
/// operands. Definitions are left alone; `to` must be available at each read.
pub fn replace_uses(f: &mut LirFunction, from: Reg, to: Reg) -> bool {
    let mut replaced = false;
    for b in &mut f.blocks {
        for inst in &mut b.insts {
            replace_inst_uses(inst, from, to, &mut replaced);
        }
        match &mut b.terminator {
            LirTerminator::Branch { cond, .. } => swap_reg(cond, from, to, &mut replaced),
            LirTerminator::Return(regs) => {
                for r in regs {
                    swap_reg(r, from, to, &mut replaced);
                }
            }
            _ => {}
        }
    }
    replaced
}

fn swap_reg(r: &mut Reg, from: Reg, to: Reg, replaced: &mut bool) {
    if *r == from {
        *r = to;
        *replaced = true;
    }
}

fn replace_inst_uses(inst: &mut LirInst, from: Reg, to: Reg, replaced: &mut bool) {
    let mut swap = |r: &mut Reg| {
        if *r == from {
            *r = to;
            *replaced = true;
        }
    };
    match inst {
        LirInst::Alloca { count, .. } => swap(count),
        LirInst::BinOp { lhs, rhs, .. } | LirInst::Cmp { lhs, rhs, .. } => {
            swap(lhs);
            swap(rhs);
        }
        LirInst::UnOp { src, .. } | LirInst::Cast { src, .. } => swap(src),
        LirInst::Gep { base, index, .. } => {
            swap(base);
            swap(index);
        }
        LirInst::PtrDiff { lhs, rhs, .. } => {
            swap(lhs);
            swap(rhs);
        }
        LirInst::Load { addr, .. } => swap(addr),
        LirInst::Asm { operands, .. } => {
            for op in operands {
                swap(&mut op.reg);
            }
        }
        LirInst::Store { addr, src, .. } => {
            swap(addr);
            swap(src);
        }
        LirInst::Call { args, .. } => {
            for a in args {
                swap(a);
            }
        }
        LirInst::MakeClosure { env, .. } => {
            if let Some(env) = env {
                swap(env);
            }
        }
        LirInst::CallIndirect { callee, args, .. } => {
            swap(callee);
            for a in args {
                swap(a);
            }
        }
        LirInst::Spawn { target, args } => {
            if let LirSpawnTarget::Indirect { callee, .. } = target {
                swap(callee);
            }
            for a in args {
                swap(a);
            }
        }
        LirInst::Select { cases, .. } => {
            for case in cases {
                match case {
                    LirSelectCase::Send { chan, value, .. } => {
                        swap(chan);
                        swap(value);
                    }
                    LirSelectCase::Recv { chan, dst, ok, .. } => {
                        swap(chan);
                        for r in dst.iter_mut().chain(ok.iter_mut()) {
                            swap(r);
                        }
                    }
                }
            }
        }
        LirInst::MarkVariadic | LirInst::FrameAddr { .. } | LirInst::ReturnAddr { .. } => {}
        LirInst::VaStart { ap, .. } | LirInst::VaEnd { ap } => swap(ap),
        LirInst::VaCopy { dst, src } => {
            swap(dst);
            swap(src);
        }
        LirInst::VaArg { ap, .. } => swap(ap),
        LirInst::DeferPush { thunk, .. } => swap(thunk),
        LirInst::Phi { incomings, .. } => {
            for (_, r) in incomings {
                swap(r);
            }
        }
        LirInst::DynBox { src, .. }
        | LirInst::DynUnbox { src, .. }
        | LirInst::DynUnary { src, .. } => swap(src),
        LirInst::DynBinary { lhs, rhs, .. } => {
            swap(lhs);
            swap(rhs);
        }
        LirInst::DynContainer { args, .. }
        | LirInst::Slice { args, .. }
        | LirInst::Str { args, .. }
        | LirInst::Map { args, .. }
        | LirInst::Interface { args, .. }
        | LirInst::Chan { args, .. }
        | LirInst::Exception { args, .. } => {
            for a in args {
                swap(a);
            }
        }
        LirInst::ConstInt { .. }
        | LirInst::ConstBool { .. }
        | LirInst::ConstFloat { .. }
        | LirInst::ConstDyn { .. }
        | LirInst::ConstFunc { .. }
        | LirInst::CellAddr { .. }
        | LirInst::DeferRun => {}
    }
}

pub fn count_instructions(f: &LirFunction) -> usize {
    f.blocks.iter().map(|b| b.insts.len()).sum()
}

/// Whether executing an instruction can raise a runtime fault. Dead code that
/// can trap must stay - the answer is syntactic, not value-sensitive.
pub fn may_trap(inst: &LirInst) -> bool {
    match inst {
        LirInst::CellAddr { .. } => false,
        LirInst::BinOp {
            op, ty, checked, ..
        } => {
            match op {
                BinOpKind::And | BinOpKind::Or | BinOpKind::Xor => false,
                // Wrong shift counts fault under every overflow policy.
                BinOpKind::Shl | BinOpKind::Shr => true,
                BinOpKind::Div | BinOpKind::Rem => true,
                // Unsigned arithmetic and floats wrap or go infinite, they never fault.
                BinOpKind::Add | BinOpKind::Sub | BinOpKind::Mul => *checked && is_signed_int(*ty),
            }
        }
        LirInst::UnOp { op, checked, .. } => *checked && *op == UnOpKind::Neg,
        LirInst::Cast { kind, .. } => *kind == CastKind::FloatToInt,
        LirInst::Alloca { .. }
        // Inline assembly executes real hardware instructions and can fault;
        // treat it as potentially trapping like loads and calls.
        | LirInst::Asm { .. }
        | LirInst::Load { .. }
        | LirInst::Store { .. }
        | LirInst::Call { .. }
        | LirInst::CallIndirect { .. }
        | LirInst::DynBox { .. }
        | LirInst::DynUnbox { .. }
        | LirInst::DynUnary { .. }
        | LirInst::DynBinary { .. }
        | LirInst::DynContainer { .. }
        // Slice, string, map and interface operations fault on allocation, bounds checks, nil receivers and unchecked assertions.
        | LirInst::Slice { .. }
        | LirInst::Str { .. }
        | LirInst::Map { .. }
        | LirInst::Interface { .. }
        // Channels, spawns, selects, defers and throws fault on nil handles and exhausted budgets.
        | LirInst::Chan { .. }
        | LirInst::Spawn { .. }
        | LirInst::Select { .. }
        | LirInst::DeferPush { .. }
        | LirInst::DeferRun
        | LirInst::Exception { .. } => true,
        LirInst::ConstInt { .. }
        | LirInst::ConstBool { .. }
        | LirInst::ConstFloat { .. }
        | LirInst::ConstDyn { .. }
        | LirInst::ConstFunc { .. }
        | LirInst::MakeClosure { .. }
        | LirInst::Cmp { .. }
        | LirInst::Gep { .. }
        | LirInst::PtrDiff { .. }
        | LirInst::Phi { .. }
        | LirInst::MarkVariadic
        | LirInst::VaStart { .. }
        | LirInst::VaEnd { .. }
        | LirInst::VaCopy { .. }
        | LirInst::VaArg { .. }
        | LirInst::FrameAddr { .. }
        | LirInst::ReturnAddr { .. } => false,
    }
}

pub fn is_signed_int(ty: LirType) -> bool {
    matches!(ty, LirType::I8 | LirType::I16 | LirType::I32 | LirType::I64)
}

pub fn is_int(ty: LirType) -> bool {
    is_signed_int(ty) || matches!(ty, LirType::U8 | LirType::U16 | LirType::U32 | LirType::U64)
}

/// Drops every block the entry cannot reach and the phi inputs that fed from
/// them. Returns how many blocks were dropped.
pub fn remove_unreachable_blocks(f: &mut LirFunction) -> usize {
    let before = f.blocks.len();
    let cfg = Cfg::build(f);
    f.blocks.retain(|b| cfg.is_reachable(b.id));
    let cfg = Cfg::build(f);
    for b in &mut f.blocks {
        for inst in &mut b.insts {
            if let LirInst::Phi { incomings, .. } = inst {
                let preds = cfg.preds.get(&b.id).cloned().unwrap_or_default();
                incomings.retain(|(pred, _)| preds.contains(pred));
            }
        }
    }
    before - f.blocks.len()
}

/// A block that only raises a runtime fault.
pub fn is_trap_only(block: &LirBlock) -> bool {
    block.insts.is_empty() && matches!(block.terminator, LirTerminator::Trap { .. })
}

/// Turns every guard branch `br cond, ok, trap` into `jump ok` and drops what
/// becomes unreachable. The condition is left behind for DCE.
pub fn strip_safety_guards(f: &mut LirFunction) -> bool {
    let mut changed = false;
    for i in 0..f.blocks.len() {
        let LirTerminator::Branch {
            if_true, if_false, ..
        } = f.blocks[i].terminator
        else {
            continue;
        };
        let trap_only = |id: usize| block_of(f, id).is_some_and(is_trap_only);
        let keep = match (trap_only(if_true), trap_only(if_false)) {
            (true, false) => Some(if_false),
            (false, true) => Some(if_true),
            _ => None,
        };
        if let Some(target) = keep {
            f.blocks[i].terminator = LirTerminator::Jump(target);
            changed = true;
        }
    }
    if remove_unreachable_blocks(f) > 0 {
        changed = true;
    }
    changed
}

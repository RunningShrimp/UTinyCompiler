//! Register/block operand renaming for cloned callee bodies.

use std::collections::BTreeMap;

use crate::{LirInst, LirSelectCase, LirSpawnTarget, Reg};

pub(super) fn rn(regs: &BTreeMap<Reg, Reg>, r: Reg) -> Reg {
    regs.get(&r).copied().unwrap_or(r)
}

/// The register `inst` defines, if any.
pub(super) fn def_slot(inst: &mut LirInst) -> Option<&mut Reg> {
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
pub(super) fn map_operands(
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

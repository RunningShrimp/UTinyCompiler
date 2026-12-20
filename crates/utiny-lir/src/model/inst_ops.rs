use super::*;

impl LirInst {
    /// The SSA register this instruction defines (if any).
    pub(crate) fn def(&self) -> Option<Reg> {
        match self {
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
            | LirInst::DynBox { dst, .. }
            | LirInst::DynUnbox { dst, .. }
            | LirInst::DynUnary { dst, .. }
            | LirInst::DynBinary { dst, .. }
            | LirInst::Str { dst, .. }
            | LirInst::Select { dst, .. }
            | LirInst::Phi { dst, .. }
            | LirInst::VaArg { dst, .. }
            | LirInst::FrameAddr { dst, .. }
            | LirInst::ReturnAddr { dst, .. } => Some(*dst),
            LirInst::DynContainer { dst, .. }
            | LirInst::Slice { dst, .. }
            | LirInst::Map { dst, .. }
            | LirInst::Interface { dst, .. }
            | LirInst::Chan { dst, .. }
            | LirInst::Exception { dst, .. } => *dst,
            LirInst::Call { dst, .. } | LirInst::CallIndirect { dst, .. } => *dst,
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

    /// The SSA registers this instruction reads.
    pub(crate) fn uses(&self) -> Vec<Reg> {
        match self {
            LirInst::ConstInt { .. }
            | LirInst::ConstBool { .. }
            | LirInst::ConstFloat { .. }
            | LirInst::ConstDyn { .. }
            | LirInst::ConstFunc { .. } => Vec::new(),
            LirInst::CellAddr { .. } => Vec::new(),
            LirInst::Alloca { count, .. } => vec![*count],
            LirInst::BinOp { lhs, rhs, .. } => vec![*lhs, *rhs],
            LirInst::UnOp { src, .. } => vec![*src],
            LirInst::Cmp { lhs, rhs, .. } => vec![*lhs, *rhs],
            LirInst::Cast { src, .. } => vec![*src],
            LirInst::Gep { base, index, .. } => vec![*base, *index],
            LirInst::PtrDiff { lhs, rhs, .. } => vec![*lhs, *rhs],
            LirInst::Load { addr, .. } => vec![*addr],
            LirInst::Store { addr, src, .. } => vec![*addr, *src],
            LirInst::Call { args, .. } => args.clone(),
            LirInst::MakeClosure { env, .. } => env.iter().copied().collect(),
            LirInst::CallIndirect { callee, args, .. } => std::iter::once(*callee)
                .chain(args.iter().copied())
                .collect(),
            LirInst::DynBox { src, .. } | LirInst::DynUnbox { src, .. } => vec![*src],
            LirInst::DynUnary { src, .. } => vec![*src],
            LirInst::DynBinary { lhs, rhs, .. } => vec![*lhs, *rhs],
            LirInst::DynContainer { args, .. }
            | LirInst::Slice { args, .. }
            | LirInst::Str { args, .. }
            | LirInst::Map { args, .. }
            | LirInst::Interface { args, .. }
            | LirInst::Chan { args, .. }
            | LirInst::Exception { args, .. } => args.clone(),
            LirInst::Asm { operands, .. } => operands.iter().map(|op| op.reg).collect(),
            LirInst::Spawn { target, args } => {
                let callee = match target {
                    LirSpawnTarget::Direct { .. } => None,
                    LirSpawnTarget::Indirect { callee, .. } => Some(*callee),
                };
                callee.into_iter().chain(args.iter().copied()).collect()
            }
            LirInst::Select { cases, .. } => {
                let mut uses = Vec::new();
                for case in cases {
                    match case {
                        LirSelectCase::Send { chan, value, .. } => {
                            uses.push(*chan);
                            uses.push(*value);
                        }
                        LirSelectCase::Recv { chan, dst, ok, .. } => {
                            uses.push(*chan);
                            uses.extend(dst.iter().copied());
                            uses.extend(ok.iter().copied());
                        }
                    }
                }
                uses
            }
            LirInst::DeferPush { thunk, .. } => vec![*thunk],
            LirInst::DeferRun => Vec::new(),
            LirInst::MarkVariadic | LirInst::FrameAddr { .. } | LirInst::ReturnAddr { .. } => {
                Vec::new()
            }
            LirInst::VaStart { ap, .. } | LirInst::VaEnd { ap } => vec![*ap],
            LirInst::VaCopy { dst, src } => vec![*dst, *src],
            LirInst::VaArg { ap, .. } => vec![*ap],
            LirInst::Phi { incomings, .. } => incomings.iter().map(|(_, r)| *r).collect(),
        }
    }

    /// The declared result type of the defined register (if typed).
    pub(crate) fn result_ty(&self) -> Option<LirType> {
        match self {
            LirInst::ConstInt { ty, .. } | LirInst::ConstFloat { ty, .. } => Some(*ty),
            LirInst::ConstBool { .. } => Some(LirType::Bool),
            LirInst::ConstDyn { .. } => Some(LirType::Dyn),
            LirInst::ConstFunc { .. }
            | LirInst::MakeClosure { .. }
            | LirInst::FrameAddr { .. }
            | LirInst::ReturnAddr { .. } => Some(LirType::Ptr),
            LirInst::Alloca { .. } | LirInst::Gep { .. } | LirInst::CellAddr { .. } => {
                Some(LirType::Ptr)
            }
            LirInst::BinOp { ty, .. }
            | LirInst::UnOp { ty, .. }
            | LirInst::Load { ty, .. }
            | LirInst::PtrDiff { ty, .. } => Some(*ty),
            LirInst::Cast { to, .. } => Some(*to),
            LirInst::Cmp { .. } => Some(LirType::Bool),
            LirInst::Call { ty, .. } | LirInst::CallIndirect { ty, .. } => *ty,
            LirInst::DynBox { .. } => Some(LirType::Dyn),
            LirInst::DynUnbox { to, .. } => Some(*to),
            LirInst::DynUnary { op, .. } => Some(op.result_ty()),
            LirInst::DynBinary { op, .. } => Some(op.result_ty()),
            LirInst::DynContainer { op, .. } => op.result_ty(),
            LirInst::Slice { op, .. } => op.result_ty(),
            LirInst::Str { op, .. } => Some(op.result_ty()),
            LirInst::Map { op, .. } => op.result_ty(),
            LirInst::Interface { op, .. } => op.result_ty(),
            LirInst::Chan { op, .. } => op.result_ty(),
            LirInst::Exception { op, .. } => op.result_ty(),
            LirInst::Select { .. } => Some(LirType::I64),
            LirInst::Phi { ty, .. } => Some(*ty),
            LirInst::VaArg { ty, .. } => Some(*ty),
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
}

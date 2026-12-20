//! r14: branch-point predicate for expressions (`can_branch`), split out of
//! `local.rs` to keep that file within the 300-line budget.

use super::*;

impl Expr {
    /// Whether evaluating `self` can emit a terminator (a short-circuit or
    /// conditional branch, or a GNU statement expression / compound literal
    /// whose body contains control flow). Lowering that has a pending operand
    /// on the IR stack (binary left operand, earlier call argument, index
    /// base) must spill it to a temporary local before a branch can end the
    /// block.
    pub(super) fn can_branch(&self) -> bool {
        match self {
            Self::Binary(BinOp::And | BinOp::Or, _, _, _)
            | Self::Ternary(..)
            | Self::CondOmitted(..)
            | Self::StatementExpression { .. }
            | Self::CompoundLiteral(..) => true,
            Self::Unary(_, e, _)
            | Self::PostIncDec(e, _, _)
            | Self::Cast(_, e, _)
            | Self::Field(e, _, _)
            | Self::Arrow(e, _, _)
            | Self::AddrOf(e, _)
            | Self::Deref(e, _) => e.can_branch(),
            Self::Assign(l, _, r, _)
            | Self::Index(l, r, _)
            | Self::Binary(_, l, r, _)
            | Self::Comma(l, r, _) => l.can_branch() || r.can_branch(),
            Self::Call(callee, args, _) => callee.can_branch() || args.iter().any(Expr::can_branch),
            Self::VaArg(ap, _, _) => ap.can_branch(),
            Self::Generic { ctrl, assocs, .. } => {
                ctrl.can_branch() || assocs.iter().any(|(_, e)| e.can_branch())
            }
            _ => false,
        }
    }
}

use super::support::TypedReg;

use super::*;

impl Lowerer<'_> {
    pub(super) fn lower_inst_float(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::FloatOpAt { ty, op, .. } => {
                let lty = self.lir_ty(*ty)?;
                if matches!(op, FloatOp::Neg) {
                    let src = self.coerce(self.pop(stack, "FloatOp unary")?, *ty)?;
                    let dst = self.fresh();
                    self.emit(LirInst::UnOp {
                        dst,
                        op: UnOpKind::Neg,
                        ty: lty,
                        src,
                        checked: false,
                    });
                    stack.push(TypedReg { reg: dst, ty: *ty });
                } else {
                    let rhs = self.coerce(self.pop(stack, "FloatOp rhs")?, *ty)?;
                    let lhs = self.coerce(self.pop(stack, "FloatOp lhs")?, *ty)?;
                    let kind = match op {
                        FloatOp::Add => BinOpKind::Add,
                        FloatOp::Sub => BinOpKind::Sub,
                        FloatOp::Mul => BinOpKind::Mul,
                        FloatOp::Div => BinOpKind::Div,
                        FloatOp::Neg => unreachable!(),
                    };
                    let dst = self.fresh();
                    self.emit(LirInst::BinOp {
                        dst,
                        op: kind,
                        ty: lty,
                        lhs,
                        rhs,
                        checked: false,
                    });
                    stack.push(TypedReg { reg: dst, ty: *ty });
                }
            }
            _ => unreachable!("lower_inst_float handles only FloatOpAt"),
        }
        Ok(())
    }
}

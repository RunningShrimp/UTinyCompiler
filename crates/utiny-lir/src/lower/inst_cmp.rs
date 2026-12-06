use super::support::TypedReg;

use super::*;

impl Lowerer<'_> {
    pub(super) fn lower_inst_cmp(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::CompareAt { ty, op, .. } => {
                let lty = self.lir_ty(*ty)?;
                let rhs = self.coerce(self.pop(stack, "CompareAt rhs")?, *ty)?;
                let lhs = self.coerce(self.pop(stack, "CompareAt lhs")?, *ty)?;
                let kind = match op {
                    CompareOpV2::Eq => CmpOpKind::Eq,
                    CompareOpV2::Ne => CmpOpKind::Ne,
                    CompareOpV2::Lt => CmpOpKind::Lt,
                    CompareOpV2::Le => CmpOpKind::Le,
                    CompareOpV2::Gt => CmpOpKind::Gt,
                    CompareOpV2::Ge => CmpOpKind::Ge,
                };
                let dst = self.fresh();
                self.emit(LirInst::Cmp {
                    dst,
                    op: kind,
                    ty: lty,
                    lhs,
                    rhs,
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.bool_id(),
                });
            }
            InstructionV2::Not => {
                let src = self.pop(stack, "Not")?;
                let dst = self.fresh();
                self.emit(LirInst::UnOp {
                    dst,
                    op: UnOpKind::Not,
                    ty: LirType::Bool,
                    src: src.reg,
                    checked: false,
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.bool_id(),
                });
            }
            _ => unreachable!("lower_inst_cmp handles only comparisons"),
        }
        Ok(())
    }
}

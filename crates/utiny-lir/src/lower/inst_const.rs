use super::support::TypedReg;

use super::*;

impl Lowerer<'_> {
    pub(super) fn lower_inst_const(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::ConstBool(b) => {
                let dst = self.fresh();
                self.emit(LirInst::ConstBool { dst, value: *b });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.bool_id(),
                });
            }
            InstructionV2::ConstInt { ty, bits } => {
                let lty = self.lir_ty(*ty)?;
                let dst = self.fresh();
                self.emit(LirInst::ConstInt {
                    dst,
                    ty: lty,
                    bits: *bits,
                });
                stack.push(TypedReg { reg: dst, ty: *ty });
            }
            InstructionV2::ConstFloat { ty, bits } => {
                let lty = self.lir_ty(*ty)?;
                let dst = self.fresh();
                self.emit(LirInst::ConstFloat {
                    dst,
                    ty: lty,
                    bits: *bits,
                });
                stack.push(TypedReg { reg: dst, ty: *ty });
            }
            InstructionV2::ConstNull(ty) => {
                let dst = self.const_int(LirType::Ptr, 0);
                stack.push(TypedReg { reg: dst, ty: *ty });
            }
            InstructionV2::ZeroInit(ty) => {
                let v = self.zero_value(*ty)?;
                stack.push(TypedReg { reg: v, ty: *ty });
            }
            _ => unreachable!("lower_inst_const handles only constant instructions"),
        }
        Ok(())
    }
}

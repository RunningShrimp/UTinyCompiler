use super::support::TypedReg;

use super::*;

impl Lowerer<'_> {
    pub(super) fn lower_inst_local(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::LoadLocal(slot) => {
                let s = self.slot(*slot)?;
                let v = self.load_value(s.ty, s.addr)?;
                stack.push(TypedReg { reg: v, ty: s.ty });
            }
            InstructionV2::StoreLocal(slot) => {
                let v = self.pop(stack, "StoreLocal")?;
                let s = self.slot(*slot)?;
                self.store_value(s.ty, s.addr, v.reg)?;
            }
            _ => unreachable!("lower_inst_local handles only local instructions"),
        }
        Ok(())
    }

    pub(super) fn lower_inst_drop(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::Drop => {
                let _ = self.pop(stack, "Drop")?;
            }
            _ => unreachable!("lower_inst_drop handles only Drop"),
        }
        Ok(())
    }
}

//! r14 card 3: IR v2 `FrameAddr` / `ReturnAddr` to LIR. Both produce a fresh
//! pointer register; `level` is the constant frame index from the builtin.

use super::support::TypedReg;

use super::*;

impl Lowerer<'_> {
    pub(super) fn lower_inst_addr(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::FrameAddr { ptr_ty, level, .. } => {
                self.lir_ty(*ptr_ty)?;
                let dst = self.fresh();
                self.emit(LirInst::FrameAddr { dst, level: *level });
                stack.push(TypedReg {
                    reg: dst,
                    ty: *ptr_ty,
                });
            }
            InstructionV2::ReturnAddr { ptr_ty, level, .. } => {
                self.lir_ty(*ptr_ty)?;
                let dst = self.fresh();
                self.emit(LirInst::ReturnAddr { dst, level: *level });
                stack.push(TypedReg {
                    reg: dst,
                    ty: *ptr_ty,
                });
            }
            _ => unreachable!("lower_inst_addr handles only frame/return address builtins"),
        }
        Ok(())
    }
}

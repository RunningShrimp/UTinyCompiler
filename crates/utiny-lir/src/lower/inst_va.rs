//! W13-A (VA-1 D, ABI-CC-07): IR v2 va_list builtins to LIR.
//!
//! The operands are pointers to the va_list storage (already verified by IR
//! verify); `VaStart` carries the last named parameter index for the
//! `__builtin_va_start(vN, vK)` rendering, and `VaArg` produces a fresh
//! register of its result type.

use super::support::TypedReg;

use super::*;

impl Lowerer<'_> {
    pub(super) fn lower_inst_va(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::VaStart { last_param, .. } => {
                let ap = self.pop(stack, "VaStart va_list")?;
                self.emit(LirInst::VaStart {
                    ap: ap.reg,
                    last_param: *last_param,
                });
            }
            InstructionV2::VaEnd { .. } => {
                let ap = self.pop(stack, "VaEnd va_list")?;
                self.emit(LirInst::VaEnd { ap: ap.reg });
            }
            InstructionV2::VaCopy { .. } => {
                let dst = self.pop(stack, "VaCopy destination")?;
                let src = self.pop(stack, "VaCopy source")?;
                self.emit(LirInst::VaCopy {
                    dst: dst.reg,
                    src: src.reg,
                });
            }
            InstructionV2::VaArg { ty, .. } => {
                let ap = self.pop(stack, "VaArg va_list")?;
                let lty = self.lir_ty(*ty)?;
                let dst = self.fresh();
                self.emit(LirInst::VaArg {
                    dst,
                    ty: lty,
                    ap: ap.reg,
                });
                stack.push(TypedReg { reg: dst, ty: *ty });
            }
            _ => unreachable!("lower_inst_va handles only the va_list builtins"),
        }
        Ok(())
    }
}

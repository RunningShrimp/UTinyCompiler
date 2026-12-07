use super::support::{TypedReg, invalid};

use super::*;

impl Lowerer<'_> {
    /// Lowers the IR v2 exception family onto one LIR instruction: entering
    /// and leaving a try region, throwing, catching, rethrowing and clearing.
    ///
    /// Unwinding stays opaque, so `catch_block` is carried as a plain block id
    /// and no CFG edge leads to it. The IR verifier already checked the block
    /// and the non-unit exception type; lowering keeps the value types in
    /// agreement with the LIR.
    pub(super) fn lower_inst_exception(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::TryPush {
                catch_block,
                exc_ty,
            } => {
                self.lir_ty(*exc_ty)?;
                self.emit(LirInst::Exception {
                    dst: None,
                    op: LirExceptionOp::TryPush {
                        catch_block: *catch_block as u32,
                    },
                    args: Vec::new(),
                });
            }
            InstructionV2::TryPop => self.emit(LirInst::Exception {
                dst: None,
                op: LirExceptionOp::TryPop,
                args: Vec::new(),
            }),
            InstructionV2::ThrowAt { exc_ty, .. } => {
                let value = self.lir_ty(*exc_ty)?;
                let thrown = self.pop(stack, "thrown value")?;
                let thrown_ty = self.lir_ty(thrown.ty)?;
                if thrown_ty != value {
                    return Err(invalid(
                        "E-IR-TYPE",
                        format!("a thrown value must have type {value:?}, got {thrown_ty:?}"),
                    ));
                }
                self.emit(LirInst::Exception {
                    dst: None,
                    op: LirExceptionOp::Throw { value },
                    args: vec![thrown.reg],
                });
            }
            InstructionV2::CatchValue { exc_ty } => {
                let value = self.lir_ty(*exc_ty)?;
                let dst = self.fresh();
                self.emit(LirInst::Exception {
                    dst: Some(dst),
                    op: LirExceptionOp::Catch { value },
                    args: Vec::new(),
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: *exc_ty,
                });
            }
            InstructionV2::RethrowAt { .. } => self.emit(LirInst::Exception {
                dst: None,
                op: LirExceptionOp::Rethrow,
                args: Vec::new(),
            }),
            InstructionV2::ClearException => self.emit(LirInst::Exception {
                dst: None,
                op: LirExceptionOp::Clear,
                args: Vec::new(),
            }),
            _ => unreachable!("lower_inst_exception handles only exception instructions"),
        }
        Ok(())
    }
}

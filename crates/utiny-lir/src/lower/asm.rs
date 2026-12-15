use super::support::{TypedReg, unsupported_type};
use super::*;

impl Lowerer<'_> {
    /// Lower `InstructionV2::AsmAt`: pop every operand (inputs were pushed
    /// last, so pop in reverse), refuse aggregates honestly, and emit the
    /// opaque barrier instruction.
    pub(super) fn lower_inst_asm(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        let InstructionV2::AsmAt {
            template,
            volatile,
            operands,
            clobbers,
            ..
        } = inst
        else {
            unreachable!("lower_inst_asm handles only asm");
        };
        let count = operands.len();
        let mut regs = Vec::with_capacity(count);
        for idx in (0..count).rev() {
            let label = if operands[idx].is_output {
                "asm output operand"
            } else {
                "asm input operand"
            };
            regs.push(self.pop(stack, label)?.reg);
        }
        regs.reverse();
        let mut lowered = Vec::with_capacity(count);
        for (op, reg) in operands.iter().zip(regs) {
            if self.is_aggregate(op.ty) {
                return Err(unsupported_type(format!(
                    "asm operand with constraint \"{}\" has an aggregate type",
                    op.constraint
                )));
            }
            lowered.push(LirAsmOperand {
                name: op.name.clone(),
                constraint: op.constraint.clone(),
                ty: self.lir_ty(op.ty)?,
                reg,
            });
        }
        self.emit(LirInst::Asm {
            template: template.clone(),
            volatile: *volatile,
            operands: lowered,
            clobbers: clobbers.clone(),
        });
        Ok(())
    }
}

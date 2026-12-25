use super::support::{TypedReg, unsupported_type};
use super::*;

impl Lowerer<'_> {
    /// Lower `InstructionV2::AsmAt`: pop every operand (inputs were pushed
    /// last, so pop in reverse), accept aggregate operands only as strict GNU
    /// memory operands (`m`/`=m`/`+m` with a known non-zero size), and emit
    /// the opaque barrier instruction.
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
            let aggregate_bytes = self.asm_aggregate_memory_bytes(op.ty, &op.constraint)?;
            if self.is_aggregate(op.ty) && aggregate_bytes.is_none() {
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
                aggregate_bytes,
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

    /// Aggregate operands are representable only as GNU memory operands:
    /// array/struct/union types (not `Complex`/`TaggedEnum`), a constraint
    /// string that is exactly `m`, `=m` or `+m` (no trimming: the emitter
    /// prints the constraint verbatim and clang rejects any whitespace inside
    /// it), and a known non-zero size.
    fn asm_aggregate_memory_bytes(
        &self,
        ty: TypeId,
        constraint: &str,
    ) -> DiagnosticResult<Option<u64>> {
        if !matches!(
            self.kind(ty)?,
            TypeKind::Array { .. } | TypeKind::Struct { .. } | TypeKind::Union { .. }
        ) {
            return Ok(None);
        }
        if !matches!(constraint, "m" | "=m" | "+m") {
            return Ok(None);
        }
        Ok(self.table.size_of(ty).filter(|&bytes| bytes > 0))
    }
}

use super::support::{TypedReg, inst_name, unsupported_inst};

use super::*;

impl Lowerer<'_> {
    /// Lower the IR v2 string family onto the LIR string handle (a `Dyn`
    /// register until a dedicated string type exists).
    pub(super) fn lower_inst_str(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::StringLen => {
                let s = self.pop(stack, "string length")?;
                let dst = self.fresh();
                self.emit(LirInst::Str {
                    dst,
                    op: LirStrOp::Len,
                    args: vec![s.reg],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.i64_id(),
                });
                Ok(())
            }
            InstructionV2::StringIndexAt { .. } => {
                let idx = self.pop(stack, "string index")?;
                let s = self.pop(stack, "string index source")?;
                let dst = self.fresh();
                self.emit(LirInst::Str {
                    dst,
                    op: LirStrOp::Index,
                    args: vec![s.reg, idx.reg],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.u8_id(),
                });
                Ok(())
            }
            InstructionV2::StringSliceAt { .. } => {
                let high = self.pop(stack, "string slice high")?;
                let low = self.pop(stack, "string slice low")?;
                let s = self.pop(stack, "string slice source")?;
                let dst = self.fresh();
                self.emit(LirInst::Str {
                    dst,
                    op: LirStrOp::Slice,
                    args: vec![s.reg, low.reg, high.reg],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.string_id(),
                });
                Ok(())
            }
            InstructionV2::StringConcatAt { .. } => {
                let rhs = self.pop(stack, "string concat rhs")?;
                let lhs = self.pop(stack, "string concat lhs")?;
                let dst = self.fresh();
                self.emit(LirInst::Str {
                    dst,
                    op: LirStrOp::Concat,
                    args: vec![lhs.reg, rhs.reg],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.string_id(),
                });
                Ok(())
            }
            other => Err(unsupported_inst(format!(
                "instruction {} is not a string instruction",
                inst_name(other)
            ))),
        }
    }
}

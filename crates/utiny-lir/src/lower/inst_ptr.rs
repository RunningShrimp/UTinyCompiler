use super::support::TypedReg;

use super::*;

impl Lowerer<'_> {
    pub(super) fn lower_inst_ptr(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::MarkReadonly { .. } => {
                // The VM consumes the operand (`step_ptr.rs` pops the pointer
                // without pushing it back); read-only tracking is a
                // VM-memory-model concern with no lowered form. Pushing the
                // popped value back here used to leave a phantom operand that
                // shifted every later multi-pop binding by one slot, e.g. the
                // final `StorePtrAt` of a global string-literal init stored
                // the literal buffer into itself instead of into its cell.
                self.pop(stack, "MarkReadonly")?;
            }
            InstructionV2::LoadPtrAt { ptr_ty, .. } => {
                let target = self.pointee(*ptr_ty)?;
                let p = self.pop(stack, "LoadPtrAt")?;
                let v = self.load_value(target, p.reg)?;
                stack.push(TypedReg { reg: v, ty: target });
            }
            InstructionV2::StorePtrAt { ptr_ty, .. } => {
                let target = self.pointee(*ptr_ty)?;
                let val = self.pop(stack, "StorePtrAt value")?;
                let p = self.pop(stack, "StorePtrAt pointer")?;
                self.store_value(target, p.reg, val.reg)?;
            }
            InstructionV2::PtrAddAt { ptr_ty, .. } => {
                let target = self.pointee(*ptr_ty)?;
                let scale = self.size_of(target)?;
                let off = self.pop(stack, "PtrAddAt offset")?;
                let p = self.pop(stack, "PtrAddAt pointer")?;
                let dst = self.gep_scaled(p.reg, off.reg, scale);
                stack.push(TypedReg {
                    reg: dst,
                    ty: *ptr_ty,
                });
            }
            InstructionV2::PtrDiffAt { ptr_ty, .. } => {
                let target = self.pointee(*ptr_ty)?;
                let scale = self.size_of(target)?;
                let rhs = self.pop(stack, "PtrDiffAt rhs")?;
                let lhs = self.pop(stack, "PtrDiffAt lhs")?;
                let dst = self.fresh();
                self.emit(LirInst::PtrDiff {
                    dst,
                    ty: LirType::I64,
                    lhs: lhs.reg,
                    rhs: rhs.reg,
                    scale,
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.i64_id(),
                });
            }
            _ => unreachable!("lower_inst_ptr handles only pointer instructions"),
        }
        Ok(())
    }
}

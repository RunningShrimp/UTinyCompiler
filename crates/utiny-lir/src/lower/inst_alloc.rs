use super::support::TypedReg;

use super::*;

impl Lowerer<'_> {
    pub(super) fn lower_inst_alloc(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::StackAllocAt {
                ptr_ty,
                count_on_stack,
                ..
            } => {
                let target = self.pointee(*ptr_ty)?;
                let size = self.size_of(target)?;
                let count = if *count_on_stack {
                    self.pop(stack, "StackAllocAt count")?.reg
                } else {
                    self.const_i64(1)
                };
                let dst = self.alloca(size, count);
                stack.push(TypedReg {
                    reg: dst,
                    ty: *ptr_ty,
                });
            }
            InstructionV2::HeapAllocAt {
                ptr_ty,
                count_on_stack,
                ..
            } => {
                let target = self.pointee(*ptr_ty)?;
                let size = self.size_of(target)?;
                let total = if *count_on_stack {
                    let c = self.pop(stack, "HeapAllocAt count")?;
                    let c64 = self.widen_i64(c)?;
                    let sz = self.const_i64(size);
                    let dst = self.fresh();
                    self.emit(LirInst::BinOp {
                        dst,
                        op: BinOpKind::Mul,
                        ty: LirType::I64,
                        lhs: sz,
                        rhs: c64,
                        checked: false,
                    });
                    dst
                } else {
                    self.const_i64(size)
                };
                let dst = self.fresh();
                self.emit(LirInst::Call {
                    dst: Some(dst),
                    ty: Some(LirType::Ptr),
                    callee: "malloc".to_owned(),
                    args: vec![total],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: *ptr_ty,
                });
            }
            InstructionV2::HeapFreeAt { .. } => {
                let p = self.pop(stack, "HeapFreeAt")?;
                self.emit(LirInst::Call {
                    dst: None,
                    ty: None,
                    callee: "free".to_owned(),
                    args: vec![p.reg],
                });
            }
            _ => unreachable!("lower_inst_alloc handles only allocation instructions"),
        }
        Ok(())
    }
}

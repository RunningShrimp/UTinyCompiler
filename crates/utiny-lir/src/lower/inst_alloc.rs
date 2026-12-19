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

                    variadic_tail: 0,
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: *ptr_ty,
                });
            }
            InstructionV2::GlobalCell { name, ptr_ty, .. } => {
                // N-01b (AC-NATIVE-12): a mutable module-level cell lowers to
                // `CellAddr` — one shared object per name across functions.
                if self.mutable_cells.contains(name) {
                    let dst = self.fresh();
                    self.emit(LirInst::CellAddr {
                        dst,
                        name: name.clone(),
                    });
                    stack.push(TypedReg {
                        reg: dst,
                        ty: *ptr_ty,
                    });
                    return Ok(());
                }
                // A named global cell lowers to one storage slot per
                // lowered function, cached by name: the module-global
                // expansion replays const init segments into the entry, so
                // the replayed references and the function's own prologue
                // reference must all observe the same slot.
                if let Some(&reg) = self.cells.get(name) {
                    stack.push(TypedReg { reg, ty: *ptr_ty });
                    return Ok(());
                }
                let target = self.pointee(*ptr_ty)?;
                let size = self.size_of(target)?;
                let count = self.const_i64(1);
                let dst = self.alloca(size, count);
                self.cells.insert(name.clone(), dst);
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

                    variadic_tail: 0,
                });
            }
            _ => unreachable!("lower_inst_alloc handles only allocation instructions"),
        }
        Ok(())
    }
}

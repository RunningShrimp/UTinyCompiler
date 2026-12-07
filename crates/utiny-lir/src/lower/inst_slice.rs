use super::support::{TypedReg, inst_name, invalid, unsupported_inst};

use super::*;

impl Lowerer<'_> {
    /// Lower the IR v2 slice family onto the opaque LIR slice handle.
    pub(super) fn lower_inst_slice(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::SliceMakeAt {
                slice_ty, has_cap, ..
            } => {
                self.require_slice(*slice_ty)?;
                let cap = if *has_cap {
                    Some(self.pop(stack, "slice make capacity")?)
                } else {
                    None
                };
                let len = self.pop(stack, "slice make length")?;
                let mut args = vec![len.reg];
                if let Some(cap) = cap {
                    args.push(cap.reg);
                }
                let dst = self.fresh();
                self.emit(LirInst::Slice {
                    dst: Some(dst),
                    op: LirSliceOp::Make { has_cap: *has_cap },
                    args,
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: *slice_ty,
                });
                Ok(())
            }
            InstructionV2::SliceSubAt {
                slice_ty, has_max, ..
            } => {
                self.require_slice(*slice_ty)?;
                let max = if *has_max {
                    Some(self.pop(stack, "slice sub max")?)
                } else {
                    None
                };
                let high = self.pop(stack, "slice sub high")?;
                let low = self.pop(stack, "slice sub low")?;
                let slice = self.pop(stack, "slice sub source")?;
                let mut args = vec![slice.reg, low.reg, high.reg];
                if let Some(max) = max {
                    args.push(max.reg);
                }
                let dst = self.fresh();
                self.emit(LirInst::Slice {
                    dst: Some(dst),
                    op: LirSliceOp::Sub { has_max: *has_max },
                    args,
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: *slice_ty,
                });
                Ok(())
            }
            InstructionV2::SliceLen(slice_ty) | InstructionV2::SliceCap(slice_ty) => {
                self.require_slice(*slice_ty)?;
                let slice = self.pop(stack, "slice length/capacity")?;
                let op = match inst {
                    InstructionV2::SliceLen(_) => LirSliceOp::Len,
                    _ => LirSliceOp::Cap,
                };
                let dst = self.fresh();
                self.emit(LirInst::Slice {
                    dst: Some(dst),
                    op,
                    args: vec![slice.reg],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.i64_id(),
                });
                Ok(())
            }
            InstructionV2::SliceGetAt { slice_ty, .. } => {
                let (elem_ty, elem) = self.slice_parts(*slice_ty)?;
                let idx = self.pop(stack, "slice get index")?;
                let slice = self.pop(stack, "slice get source")?;
                let dst = self.fresh();
                self.emit(LirInst::Slice {
                    dst: Some(dst),
                    op: LirSliceOp::Get { elem },
                    args: vec![slice.reg, idx.reg],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: elem_ty,
                });
                Ok(())
            }
            InstructionV2::SliceSetAt { slice_ty, .. } => {
                let (_, elem) = self.slice_parts(*slice_ty)?;
                let value = self.pop(stack, "slice set value")?;
                let idx = self.pop(stack, "slice set index")?;
                let slice = self.pop(stack, "slice set target")?;
                self.emit(LirInst::Slice {
                    dst: None,
                    op: LirSliceOp::Set { elem },
                    args: vec![slice.reg, idx.reg, value.reg],
                });
                Ok(())
            }
            InstructionV2::SliceAppendAt { slice_ty, .. } => {
                let (_, elem) = self.slice_parts(*slice_ty)?;
                let value = self.pop(stack, "slice append value")?;
                let slice = self.pop(stack, "slice append target")?;
                let dst = self.fresh();
                self.emit(LirInst::Slice {
                    dst: Some(dst),
                    op: LirSliceOp::Append { elem },
                    args: vec![slice.reg, value.reg],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: *slice_ty,
                });
                Ok(())
            }
            InstructionV2::SliceCopyAt { slice_ty, .. } => {
                self.require_slice(*slice_ty)?;
                let src = self.pop(stack, "slice copy source")?;
                let dst_slice = self.pop(stack, "slice copy destination")?;
                let dst = self.fresh();
                self.emit(LirInst::Slice {
                    dst: Some(dst),
                    op: LirSliceOp::Copy,
                    args: vec![dst_slice.reg, src.reg],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.i64_id(),
                });
                Ok(())
            }
            other => Err(unsupported_inst(format!(
                "{} is not a slice instruction",
                inst_name(other)
            ))),
        }
    }

    fn require_slice(&self, ty: TypeId) -> DiagnosticResult<()> {
        match self.kind(ty)? {
            TypeKind::Slice { .. } => Ok(()),
            other => Err(invalid(
                "E-IR-TYPE",
                format!("expected a slice type, got {other:?}"),
            )),
        }
    }
}

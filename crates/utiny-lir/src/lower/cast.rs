use super::support::{TypedReg, unsupported_type};

use super::*;

impl Lowerer<'_> {
    pub(super) fn lower_inst_cast(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::CastAt { from, to, mode, .. } => {
                let src = self.pop(stack, "CastAt")?;
                let v = self.lower_cast(src, *from, *to, *mode)?;
                stack.push(TypedReg { reg: v, ty: *to });
            }
            _ => unreachable!("lower_inst_cast handles only CastAt"),
        }
        Ok(())
    }

    pub(super) fn lower_cast(
        &mut self,
        src: TypedReg,
        from: TypeId,
        to: TypeId,
        mode: CastMode,
    ) -> DiagnosticResult<Reg> {
        let from_lty = self.lir_ty(from)?;
        let to_lty = self.lir_ty(to)?;
        let kind = match mode {
            CastMode::IntToInt => {
                let (fw, fsigned) = self.int_shape(from)?;
                let (tw, _) = self.int_shape(to)?;
                if tw < fw {
                    CastKind::Trunc
                } else if tw > fw {
                    if fsigned {
                        CastKind::Sext
                    } else {
                        CastKind::Zext
                    }
                } else {
                    CastKind::Bitcast
                }
            }
            CastMode::IntToFloat => CastKind::IntToFloat,
            CastMode::FloatToIntC11 | CastMode::FloatToIntGo => CastKind::FloatToInt,
            CastMode::FloatToFloat => CastKind::FloatToFloat,
            CastMode::BoolToInt => CastKind::Zext,
            CastMode::ScalarToBool => {
                let zero = self.const_zero(from_lty);
                let dst = self.fresh();
                self.emit(LirInst::Cmp {
                    dst,
                    op: CmpOpKind::Ne,
                    ty: from_lty,
                    lhs: src.reg,
                    rhs: zero,
                });
                return Ok(dst);
            }
            CastMode::PtrToPtr => return Ok(src.reg),
            CastMode::StrToPtr => return Ok(src.reg),
            // Pointer→integer: keep the same SSA register; every backend
            // (LLVM `ptrtoint`, VM flat encoding) reinterprets the handle.
            CastMode::PtrToInt => return Ok(src.reg),
            CastMode::IntToPtr => return Ok(src.reg),
            // A byte slice becomes an opaque string handle; the string runtime
            // copies the bytes, so the cast is a `LirStrOp::FromBytes`.
            CastMode::BytesToString => {
                let dst = self.fresh();
                self.emit(LirInst::Str {
                    dst,
                    op: LirStrOp::FromBytes,
                    args: vec![src.reg],
                });
                return Ok(dst);
            }
            other => {
                return Err(unsupported_type(format!(
                    "cast mode {other:?} is not yet lowerable to LIR"
                )));
            }
        };
        let dst = self.fresh();
        self.emit(LirInst::Cast {
            dst,
            kind,
            from: from_lty,
            to: to_lty,
            src: src.reg,
        });
        Ok(dst)
    }
}

use super::*;

impl Lowerer<'_> {
    pub(super) fn widen_i64(&mut self, v: TypedReg) -> DiagnosticResult<Reg> {
        let lty = self.lir_ty(v.ty)?;
        if lty == LirType::I64 {
            return Ok(v.reg);
        }
        let kind = if matches!(
            lty,
            LirType::Bool | LirType::U8 | LirType::U16 | LirType::U32 | LirType::U64
        ) {
            CastKind::Zext
        } else {
            CastKind::Sext
        };
        let dst = self.fresh();
        self.emit(LirInst::Cast {
            dst,
            kind,
            from: lty,
            to: LirType::I64,
            src: v.reg,
        });
        Ok(dst)
    }

    pub(super) fn ensure_bool(&mut self, v: TypedReg) -> DiagnosticResult<Reg> {
        let lty = self.lir_ty(v.ty)?;
        if lty == LirType::Bool {
            return Ok(v.reg);
        }
        let zero = self.const_zero(lty);
        let dst = self.fresh();
        self.emit(LirInst::Cmp {
            dst,
            op: CmpOpKind::Ne,
            ty: lty,
            lhs: v.reg,
            rhs: zero,
        });
        Ok(dst)
    }

    /// Coerces an operand whose IR type differs from the operation type: IR v2
    /// accepts any integer width for shift amounts, LIR needs an explicit cast.
    pub(super) fn coerce(&mut self, v: TypedReg, to: TypeId) -> DiagnosticResult<Reg> {
        let from_lty = self.lir_ty(v.ty)?;
        let to_lty = self.lir_ty(to)?;
        if from_lty == to_lty {
            return Ok(v.reg);
        }
        let kind = match (self.int_shape(v.ty), self.int_shape(to)) {
            (Ok((fw, fsigned)), Ok((tw, _))) => {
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
            _ if matches!(self.kind(v.ty)?, TypeKind::Float { .. })
                && matches!(self.kind(to)?, TypeKind::Float { .. }) =>
            {
                CastKind::FloatToFloat
            }
            _ => CastKind::Bitcast,
        };
        let dst = self.fresh();
        self.emit(LirInst::Cast {
            dst,
            kind,
            from: from_lty,
            to: to_lty,
            src: v.reg,
        });
        Ok(dst)
    }

    pub(super) fn guard_index(&mut self, idx: TypedReg, len: u64) -> DiagnosticResult<()> {
        let lty = self.lir_ty(idx.ty)?;
        let uty = unsigned_of(lty);
        let idx_u = if uty == lty {
            idx.reg
        } else {
            let dst = self.fresh();
            self.emit(LirInst::Cast {
                dst,
                kind: CastKind::Bitcast,
                from: lty,
                to: uty,
                src: idx.reg,
            });
            dst
        };
        let limit = self.const_int(uty, len);
        let cond = self.fresh();
        self.emit(LirInst::Cmp {
            dst: cond,
            op: CmpOpKind::Lt,
            ty: uty,
            lhs: idx_u,
            rhs: limit,
        });
        self.guard(cond, "E-VM-ARRAY-BOUNDS");
        Ok(())
    }
}

fn unsigned_of(ty: LirType) -> LirType {
    match ty {
        LirType::I8 => LirType::U8,
        LirType::I16 => LirType::U16,
        LirType::I32 => LirType::U32,
        LirType::I64 => LirType::U64,
        other => other,
    }
}

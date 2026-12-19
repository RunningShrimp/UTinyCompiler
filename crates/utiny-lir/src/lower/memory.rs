use super::*;

impl Lowerer<'_> {
    // ---- value helpers ---------------------------------------------------

    pub(super) fn const_int(&mut self, ty: LirType, bits: u64) -> Reg {
        let dst = self.fresh();
        self.emit(LirInst::ConstInt { dst, ty, bits });
        dst
    }

    pub(super) fn const_i64(&mut self, bits: u64) -> Reg {
        self.const_int(LirType::I64, bits)
    }

    pub(super) fn const_zero(&mut self, ty: LirType) -> Reg {
        let dst = self.fresh();
        match ty {
            LirType::Bool => self.emit(LirInst::ConstBool { dst, value: false }),
            LirType::F32 | LirType::F64 => self.emit(LirInst::ConstFloat { dst, ty, bits: 0 }),
            LirType::Dyn => self.emit(LirInst::ConstDyn {
                dst,
                lit: LirDynLiteral::Null,
            }),
            _ => self.emit(LirInst::ConstInt { dst, ty, bits: 0 }),
        }
        dst
    }

    pub(super) fn alloca(&mut self, size: u64, count: Reg) -> Reg {
        let dst = self.fresh();
        self.emit(LirInst::Alloca { dst, size, count });
        dst
    }

    pub(super) fn alloca_value(&mut self, ty: TypeId) -> DiagnosticResult<Reg> {
        let size = self.size_of(ty)?;
        let one = self.const_i64(1);
        Ok(self.alloca(size, one))
    }

    pub(super) fn gep_const(&mut self, base: Reg, offset: u64) -> Reg {
        let index = self.const_i64(offset);
        self.gep_scaled(base, index, 1)
    }

    pub(super) fn gep_scaled(&mut self, base: Reg, index: Reg, scale: u64) -> Reg {
        let dst = self.fresh();
        self.emit(LirInst::Gep {
            dst,
            base,
            index,
            scale,
        });
        dst
    }

    pub(super) fn memcpy(&mut self, dst: Reg, src: Reg, size: u64) {
        let n = self.const_i64(size);
        self.emit(LirInst::Call {
            dst: None,
            ty: None,
            callee: "memcpy".to_owned(),
            args: vec![dst, src, n],

            variadic_tail: 0,
        });
    }

    pub(super) fn memset_zero(&mut self, dst: Reg, size: u64) {
        let fill = self.const_int(LirType::I32, 0);
        let n = self.const_i64(size);
        self.emit(LirInst::Call {
            dst: None,
            ty: None,
            callee: "memset".to_owned(),
            args: vec![dst, fill, n],

            variadic_tail: 0,
        });
    }

    pub(super) fn load_value(&mut self, ty: TypeId, addr: Reg) -> DiagnosticResult<Reg> {
        if self.is_aggregate(ty) {
            let size = self.size_of(ty)?;
            let tmp = self.alloca_value(ty)?;
            self.memcpy(tmp, addr, size);
            return Ok(tmp);
        }
        let lty = self.lir_ty(ty)?;
        let dst = self.fresh();
        self.emit(LirInst::Load { dst, ty: lty, addr });
        Ok(dst)
    }

    pub(super) fn store_value(&mut self, ty: TypeId, addr: Reg, src: Reg) -> DiagnosticResult<()> {
        if self.is_aggregate(ty) {
            let size = self.size_of(ty)?;
            self.memcpy(addr, src, size);
            return Ok(());
        }
        let lty = self.lir_ty(ty)?;
        self.emit(LirInst::Store { ty: lty, addr, src });
        Ok(())
    }

    pub(super) fn zero_value(&mut self, ty: TypeId) -> DiagnosticResult<Reg> {
        if self.is_aggregate(ty) {
            let size = self.size_of(ty)?;
            let dst = self.alloca_value(ty)?;
            self.memset_zero(dst, size);
            return Ok(dst);
        }
        let lty = self.lir_ty(ty)?;
        Ok(self.const_zero(lty))
    }
}

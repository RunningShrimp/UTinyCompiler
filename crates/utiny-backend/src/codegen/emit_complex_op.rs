use super::*;

impl<'e, 'a> FuncCodegen<'e, 'a> {
    // ------------------------------------------------------------- complex ops

    pub(super) fn emit_complex_op(&mut self, ty: TypeId, op: ComplexOp) -> DiagnosticResult<()> {
        let width = match self.ctx.kind(ty)? {
            TypeKind::Complex { elem } => *elem,
            _ => unreachable!(),
        };
        let ft = match width {
            FloatWidth::F32 => "float",
            FloatWidth::F64 => "double",
        };
        let ct = self.llvm_ty(ty)?;
        let fty = match width {
            FloatWidth::F32 => self.find_float_ty(FloatWidth::F32)?,
            FloatWidth::F64 => self.find_float_ty(FloatWidth::F64)?,
        };
        match op {
            ComplexOp::Make => {
                let (_, im) = self.pop()?;
                let (_, re) = self.pop()?;
                let a = self.v();
                self.line(format!("{a} = insertvalue {ct} undef, {ft} {re}, 0"));
                let b = self.v();
                self.line(format!("{b} = insertvalue {ct} {a}, {ft} {im}, 1"));
                self.push(ty, b);
            }
            ComplexOp::Real => {
                let (_, c) = self.pop()?;
                let r = self.v();
                self.line(format!("{r} = extractvalue {ct} {c}, 0"));
                self.push(fty, r);
            }
            ComplexOp::Imag => {
                let (_, c) = self.pop()?;
                let r = self.v();
                self.line(format!("{r} = extractvalue {ct} {c}, 1"));
                self.push(fty, r);
            }
            ComplexOp::Neg => {
                let (_, c) = self.pop()?;
                let re = self.v();
                self.line(format!("{re} = extractvalue {ct} {c}, 0"));
                let im = self.v();
                self.line(format!("{im} = extractvalue {ct} {c}, 1"));
                let nre = self.v();
                self.line(format!("{nre} = fneg {ft} {re}"));
                let nim = self.v();
                self.line(format!("{nim} = fneg {ft} {im}"));
                let a = self.v();
                self.line(format!("{a} = insertvalue {ct} undef, {ft} {nre}, 0"));
                let b = self.v();
                self.line(format!("{b} = insertvalue {ct} {a}, {ft} {nim}, 1"));
                self.push(ty, b);
            }
            ComplexOp::Add | ComplexOp::Sub => {
                let (_, y) = self.pop()?;
                let (_, x) = self.pop()?;
                let fname = match op {
                    ComplexOp::Add => "fadd",
                    _ => "fsub",
                };
                let xr = self.v();
                self.line(format!("{xr} = extractvalue {ct} {x}, 0"));
                let xi = self.v();
                self.line(format!("{xi} = extractvalue {ct} {x}, 1"));
                let yr = self.v();
                self.line(format!("{yr} = extractvalue {ct} {y}, 0"));
                let yi = self.v();
                self.line(format!("{yi} = extractvalue {ct} {y}, 1"));
                let rr = self.v();
                self.line(format!("{rr} = {fname} {ft} {xr}, {yr}"));
                let ri = self.v();
                self.line(format!("{ri} = {fname} {ft} {xi}, {yi}"));
                let cr = self.canon_nan(&rr, width);
                let ci = self.canon_nan(&ri, width);
                let a = self.v();
                self.line(format!("{a} = insertvalue {ct} undef, {ft} {cr}, 0"));
                let b = self.v();
                self.line(format!("{b} = insertvalue {ct} {a}, {ft} {ci}, 1"));
                self.push(ty, b);
            }
            ComplexOp::Mul | ComplexOp::Div => {
                let (_, y) = self.pop()?;
                let (_, x) = self.pop()?;
                let xr = self.v();
                self.line(format!("{xr} = extractvalue {ct} {x}, 0"));
                let xi = self.v();
                self.line(format!("{xi} = extractvalue {ct} {x}, 1"));
                let yr = self.v();
                self.line(format!("{yr} = extractvalue {ct} {y}, 0"));
                let yi = self.v();
                self.line(format!("{yi} = extractvalue {ct} {y}, 1"));
                let (rr, ri);
                if matches!(op, ComplexOp::Mul) {
                    let t1 = self.v();
                    self.line(format!("{t1} = fmul {ft} {xr}, {yr}"));
                    let t2 = self.v();
                    self.line(format!("{t2} = fmul {ft} {xi}, {yi}"));
                    let t3 = self.v();
                    self.line(format!("{t3} = fmul {ft} {xr}, {yi}"));
                    let t4 = self.v();
                    self.line(format!("{t4} = fmul {ft} {xi}, {yr}"));
                    let r1 = self.v();
                    self.line(format!("{r1} = fsub {ft} {t1}, {t2}"));
                    let r2 = self.v();
                    self.line(format!("{r2} = fadd {ft} {t3}, {t4}"));
                    rr = r1;
                    ri = r2;
                } else {
                    let d1 = self.v();
                    self.line(format!("{d1} = fmul {ft} {yr}, {yr}"));
                    let d2 = self.v();
                    self.line(format!("{d2} = fmul {ft} {yi}, {yi}"));
                    let den = self.v();
                    self.line(format!("{den} = fadd {ft} {d1}, {d2}"));
                    let n1 = self.v();
                    self.line(format!("{n1} = fmul {ft} {xr}, {yr}"));
                    let n2 = self.v();
                    self.line(format!("{n2} = fmul {ft} {xi}, {yi}"));
                    let nre = self.v();
                    self.line(format!("{nre} = fadd {ft} {n1}, {n2}"));
                    let n3 = self.v();
                    self.line(format!("{n3} = fmul {ft} {xi}, {yr}"));
                    let n4 = self.v();
                    self.line(format!("{n4} = fmul {ft} {xr}, {yi}"));
                    let nim = self.v();
                    self.line(format!("{nim} = fsub {ft} {n3}, {n4}"));
                    let r1 = self.v();
                    self.line(format!("{r1} = fdiv {ft} {nre}, {den}"));
                    let r2 = self.v();
                    self.line(format!("{r2} = fdiv {ft} {nim}, {den}"));
                    rr = r1;
                    ri = r2;
                }
                let cr = self.canon_nan(&rr, width);
                let ci = self.canon_nan(&ri, width);
                let a = self.v();
                self.line(format!("{a} = insertvalue {ct} undef, {ft} {cr}, 0"));
                let b = self.v();
                self.line(format!("{b} = insertvalue {ct} {a}, {ft} {ci}, 1"));
                self.push(ty, b);
            }
        }
        Ok(())
    }

    pub(super) fn find_float_ty(&self, width: FloatWidth) -> DiagnosticResult<TypeId> {
        Ok(match width {
            FloatWidth::F32 => TypeId(10),
            FloatWidth::F64 => TypeId(11),
        })
    }
}

use super::support::{TypedReg, invalid};

use super::*;

impl Lowerer<'_> {
    /// Lowers the IR v2 complex family onto stack memory and ordinary float
    /// instructions: a complex value is a Ptr to a two-float block in the
    /// current frame, re at offset 0 and im at elem.bytes(). No new LIR
    /// instruction or type is needed. Only Make, Real and Imag are exercised
    /// by the Python runtime; the arithmetic forms are exact IEEE float
    /// operations on each half (Mul/Div use the plain formulas, not the
    /// scaled algorithm of utiny_core::numerics).
    pub(super) fn lower_inst_complex(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        let InstructionV2::ComplexOpAt { ty, op, .. } = inst else {
            unreachable!("lower_inst_complex receives only ComplexOpAt");
        };
        let (elem_ty, float_ty, bytes) = self.complex_parts(*ty)?;
        match op {
            ComplexOp::Make => {
                let im = self.pop(stack, "ComplexOpAt")?;
                let re = self.pop(stack, "ComplexOpAt")?;
                let base = self.alloca_value(*ty)?;
                self.store_complex_half(base, 0, elem_ty, re.reg)?;
                self.store_complex_half(base, bytes, elem_ty, im.reg)?;
                stack.push(TypedReg { reg: base, ty: *ty });
            }
            ComplexOp::Real | ComplexOp::Imag => {
                let value = self.pop(stack, "ComplexOpAt")?;
                let offset = if matches!(op, ComplexOp::Real) {
                    0
                } else {
                    bytes
                };
                let part = self.load_complex_half(value.reg, offset, elem_ty)?;
                stack.push(TypedReg {
                    reg: part,
                    ty: elem_ty,
                });
            }
            ComplexOp::Neg => {
                let value = self.pop(stack, "ComplexOpAt")?;
                let base = self.alloca_value(*ty)?;
                for offset in [0, bytes] {
                    let part = self.load_complex_half(value.reg, offset, elem_ty)?;
                    let zero = self.const_zero(float_ty);
                    let neg = self.float_binop(BinOpKind::Sub, float_ty, zero, part);
                    self.store_complex_half(base, offset, elem_ty, neg)?;
                }
                stack.push(TypedReg { reg: base, ty: *ty });
            }
            ComplexOp::Add | ComplexOp::Sub | ComplexOp::Mul | ComplexOp::Div => {
                let rhs = self.pop(stack, "ComplexOpAt")?;
                let lhs = self.pop(stack, "ComplexOpAt")?;
                let base = self.alloca_value(*ty)?;
                let (re, im) =
                    self.complex_arith(*op, float_ty, elem_ty, bytes, lhs.reg, rhs.reg)?;
                self.store_complex_half(base, 0, elem_ty, re)?;
                self.store_complex_half(base, bytes, elem_ty, im)?;
                stack.push(TypedReg { reg: base, ty: *ty });
            }
        }
        Ok(())
    }

    /// Reads the element TypeId, its LIR float type and the imaginary offset
    /// out of a complex type.
    fn complex_parts(&self, ty: TypeId) -> DiagnosticResult<(TypeId, LirType, u64)> {
        let elem = match self.kind(ty)? {
            TypeKind::Complex { elem } => *elem,
            other => {
                return Err(invalid(
                    "E-IR-TYPE",
                    format!("expected a complex type, got {other:?}"),
                ));
            }
        };
        let float_ty = match elem {
            FloatWidth::F32 => LirType::F32,
            FloatWidth::F64 => LirType::F64,
        };
        Ok((self.table.float_id(elem), float_ty, elem.bytes()))
    }

    fn load_complex_half(
        &mut self,
        base: Reg,
        offset: u64,
        elem_ty: TypeId,
    ) -> DiagnosticResult<Reg> {
        let addr = self.gep_const(base, offset);
        self.load_value(elem_ty, addr)
    }

    fn store_complex_half(
        &mut self,
        base: Reg,
        offset: u64,
        elem_ty: TypeId,
        src: Reg,
    ) -> DiagnosticResult<()> {
        let addr = self.gep_const(base, offset);
        self.store_value(elem_ty, addr, src)
    }

    fn float_binop(&mut self, op: BinOpKind, ty: LirType, lhs: Reg, rhs: Reg) -> Reg {
        let dst = self.fresh();
        self.emit(LirInst::BinOp {
            dst,
            op,
            ty,
            lhs,
            rhs,
            checked: false,
        });
        dst
    }

    fn complex_arith(
        &mut self,
        op: ComplexOp,
        float_ty: LirType,
        elem_ty: TypeId,
        bytes: u64,
        lhs: Reg,
        rhs: Reg,
    ) -> DiagnosticResult<(Reg, Reg)> {
        let lr = self.load_complex_half(lhs, 0, elem_ty)?;
        let li = self.load_complex_half(lhs, bytes, elem_ty)?;
        let rr = self.load_complex_half(rhs, 0, elem_ty)?;
        let ri = self.load_complex_half(rhs, bytes, elem_ty)?;
        let (re, im) = match op {
            ComplexOp::Add | ComplexOp::Sub => {
                let kind = if matches!(op, ComplexOp::Add) {
                    BinOpKind::Add
                } else {
                    BinOpKind::Sub
                };
                let re = self.float_binop(kind, float_ty, lr, rr);
                let im = self.float_binop(kind, float_ty, li, ri);
                (re, im)
            }
            ComplexOp::Mul => {
                let ac = self.float_binop(BinOpKind::Mul, float_ty, lr, rr);
                let bd = self.float_binop(BinOpKind::Mul, float_ty, li, ri);
                let re = self.float_binop(BinOpKind::Sub, float_ty, ac, bd);
                let ad = self.float_binop(BinOpKind::Mul, float_ty, lr, ri);
                let bc = self.float_binop(BinOpKind::Mul, float_ty, li, rr);
                let im = self.float_binop(BinOpKind::Add, float_ty, ad, bc);
                (re, im)
            }
            ComplexOp::Div => {
                let ac = self.float_binop(BinOpKind::Mul, float_ty, lr, rr);
                let bd = self.float_binop(BinOpKind::Mul, float_ty, li, ri);
                let num_re = self.float_binop(BinOpKind::Add, float_ty, ac, bd);
                let bc = self.float_binop(BinOpKind::Mul, float_ty, li, rr);
                let ad = self.float_binop(BinOpKind::Mul, float_ty, lr, ri);
                let num_im = self.float_binop(BinOpKind::Sub, float_ty, bc, ad);
                let cc = self.float_binop(BinOpKind::Mul, float_ty, rr, rr);
                let dd = self.float_binop(BinOpKind::Mul, float_ty, ri, ri);
                let den = self.float_binop(BinOpKind::Add, float_ty, cc, dd);
                let re = self.float_binop(BinOpKind::Div, float_ty, num_re, den);
                let im = self.float_binop(BinOpKind::Div, float_ty, num_im, den);
                (re, im)
            }
            _ => unreachable!("complex_arith receives only binary complex ops"),
        };
        Ok((re, im))
    }
}

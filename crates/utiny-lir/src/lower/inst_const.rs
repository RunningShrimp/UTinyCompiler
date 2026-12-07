use super::support::TypedReg;

use super::*;

/// Convert the IR literal into the LIR-owned mirror (LIR must not depend on
/// HIR types outside the lowering boundary).
fn lir_dyn_literal(lit: &DynLiteral) -> LirDynLiteral {
    match lit {
        DynLiteral::Null => LirDynLiteral::Null,
        DynLiteral::Bool(b) => LirDynLiteral::Bool(*b),
        DynLiteral::BigInt(dec) => LirDynLiteral::BigInt(dec.clone()),
        DynLiteral::Float(bits) => LirDynLiteral::Float(*bits),
        DynLiteral::Complex { re_bits, im_bits } => LirDynLiteral::Complex {
            re_bits: *re_bits,
            im_bits: *im_bits,
        },
        DynLiteral::Str(bytes) => LirDynLiteral::Str(bytes.clone()),
        DynLiteral::Bytes(bytes) => LirDynLiteral::Bytes(bytes.clone()),
    }
}

impl Lowerer<'_> {
    pub(super) fn lower_inst_const(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::ConstBool(b) => {
                let dst = self.fresh();
                self.emit(LirInst::ConstBool { dst, value: *b });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.bool_id(),
                });
            }
            InstructionV2::ConstInt { ty, bits } => {
                let lty = self.lir_ty(*ty)?;
                let dst = self.fresh();
                self.emit(LirInst::ConstInt {
                    dst,
                    ty: lty,
                    bits: *bits,
                });
                stack.push(TypedReg { reg: dst, ty: *ty });
            }
            InstructionV2::ConstFloat { ty, bits } => {
                let lty = self.lir_ty(*ty)?;
                let dst = self.fresh();
                self.emit(LirInst::ConstFloat {
                    dst,
                    ty: lty,
                    bits: *bits,
                });
                stack.push(TypedReg { reg: dst, ty: *ty });
            }
            InstructionV2::ConstString(bytes) => {
                let dst = self.fresh();
                self.emit(LirInst::ConstDyn {
                    dst,
                    lit: LirDynLiteral::Str(bytes.clone()),
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.string_id(),
                });
            }
            InstructionV2::ConstNull(ty) => {
                if self.lir_ty(*ty)? == LirType::Slice {
                    // A nil slice has no scalar representation; model it as the
                    // zero-length slice descriptor (len 0, no capacity).
                    let zero = self.const_int(LirType::I64, 0);
                    let dst = self.fresh();
                    self.emit(LirInst::Slice {
                        dst: Some(dst),
                        op: LirSliceOp::Make { has_cap: false },
                        args: vec![zero],
                    });
                    stack.push(TypedReg { reg: dst, ty: *ty });
                } else {
                    let dst = self.const_int(LirType::Ptr, 0);
                    stack.push(TypedReg { reg: dst, ty: *ty });
                }
            }
            InstructionV2::ConstFunc { ty, function } => {
                let dst = self.fresh();
                self.emit(LirInst::ConstFunc {
                    dst,
                    function: *function,
                });
                stack.push(TypedReg { reg: dst, ty: *ty });
            }
            InstructionV2::DynConst { lit } => {
                let dst = self.fresh();
                self.emit(LirInst::ConstDyn {
                    dst,
                    lit: lir_dyn_literal(lit),
                });
                let ty = self.dyn_value_id()?;
                stack.push(TypedReg { reg: dst, ty });
            }
            InstructionV2::ZeroInit(ty) => {
                let v = self.zero_value(*ty)?;
                stack.push(TypedReg { reg: v, ty: *ty });
            }
            _ => unreachable!("lower_inst_const handles only constant instructions"),
        }
        Ok(())
    }
}

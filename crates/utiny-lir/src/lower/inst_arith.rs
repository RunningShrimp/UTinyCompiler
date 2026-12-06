use super::support::TypedReg;

use super::*;

impl Lowerer<'_> {
    pub(super) fn lower_inst_int(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::IntOpAt {
                ty, op, overflow, ..
            } => {
                let lty = self.lir_ty(*ty)?;
                let checked = matches!(overflow, OverflowMode::Checked);
                match op {
                    IntOp::Neg | IntOp::BitNot => {
                        let src = self.coerce(self.pop(stack, "IntOp unary")?, *ty)?;
                        let dst = self.fresh();
                        let kind = if matches!(op, IntOp::Neg) {
                            UnOpKind::Neg
                        } else {
                            UnOpKind::Not
                        };
                        self.emit(LirInst::UnOp {
                            dst,
                            op: kind,
                            ty: lty,
                            src,
                            checked: checked && matches!(op, IntOp::Neg),
                        });
                        stack.push(TypedReg { reg: dst, ty: *ty });
                    }
                    _ => {
                        let rhs = self.coerce(self.pop(stack, "IntOp rhs")?, *ty)?;
                        let lhs = self.coerce(self.pop(stack, "IntOp lhs")?, *ty)?;
                        let kind = match op {
                            IntOp::Add => BinOpKind::Add,
                            IntOp::Sub => BinOpKind::Sub,
                            IntOp::Mul => BinOpKind::Mul,
                            IntOp::Div => BinOpKind::Div,
                            IntOp::Rem => BinOpKind::Rem,
                            IntOp::BitAnd => BinOpKind::And,
                            IntOp::BitOr => BinOpKind::Or,
                            IntOp::BitXor => BinOpKind::Xor,
                            IntOp::Shl => BinOpKind::Shl,
                            IntOp::Shr => BinOpKind::Shr,
                            IntOp::Neg | IntOp::BitNot => unreachable!(),
                        };
                        if matches!(op, IntOp::Div | IntOp::Rem) {
                            let zero = self.const_zero(lty);
                            let cond = self.fresh();
                            self.emit(LirInst::Cmp {
                                dst: cond,
                                op: CmpOpKind::Ne,
                                ty: lty,
                                lhs: rhs,
                                rhs: zero,
                            });
                            self.guard(cond, "E-VM-DIVIDE-BY-ZERO");
                        }
                        let dst = self.fresh();
                        self.emit(LirInst::BinOp {
                            dst,
                            op: kind,
                            ty: lty,
                            lhs,
                            rhs,
                            checked,
                        });
                        stack.push(TypedReg { reg: dst, ty: *ty });
                    }
                }
            }
            _ => unreachable!("lower_inst_int handles only IntOpAt"),
        }
        Ok(())
    }
}

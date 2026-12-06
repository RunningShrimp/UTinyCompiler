use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn emit_common_binary(
        &mut self,
        op: BinOp,
        common: C11Type,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        match op {
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let cmp = match op {
                    BinOp::Eq => CompareOpV2::Eq,
                    BinOp::Ne => CompareOpV2::Ne,
                    BinOp::Lt => CompareOpV2::Lt,
                    BinOp::Le => CompareOpV2::Le,
                    BinOp::Gt => CompareOpV2::Gt,
                    BinOp::Ge => CompareOpV2::Ge,
                    _ => unreachable!(),
                };
                let ir_ty = self.env.intern_ir(&common);
                let bool_id = self.env.table.bool_id();
                let i32_id = self.env.table.i32_id();
                self.emit(InstructionV2::CompareAt {
                    ty: ir_ty,
                    op: cmp,
                    source: self.span(span),
                });
                self.emit(InstructionV2::CastAt {
                    from: bool_id,
                    to: i32_id,
                    mode: CastMode::BoolToInt,
                    source: self.span(span),
                });
                Ok(C11Type::Int)
            }
            _ => {
                let ir_ty = self.env.intern_ir(&common);
                if common.is_complex() {
                    let cop = match op {
                        BinOp::Add => ComplexOp::Add,
                        BinOp::Sub => ComplexOp::Sub,
                        BinOp::Mul => ComplexOp::Mul,
                        BinOp::Div => ComplexOp::Div,
                        _ => unreachable!(),
                    };
                    self.emit(InstructionV2::ComplexOpAt {
                        ty: ir_ty,
                        op: cop,
                        source: self.span(span),
                    });
                } else if common.is_real_float() {
                    let fop = match op {
                        BinOp::Add => FloatOp::Add,
                        BinOp::Sub => FloatOp::Sub,
                        BinOp::Mul => FloatOp::Mul,
                        BinOp::Div => FloatOp::Div,
                        _ => unreachable!(),
                    };
                    self.emit(InstructionV2::FloatOpAt {
                        ty: ir_ty,
                        op: fop,
                        source: self.span(span),
                    });
                } else {
                    let iop = match op {
                        BinOp::Add => IntOp::Add,
                        BinOp::Sub => IntOp::Sub,
                        BinOp::Mul => IntOp::Mul,
                        BinOp::Div => IntOp::Div,
                        BinOp::Rem => IntOp::Rem,
                        BinOp::BitAnd => IntOp::BitAnd,
                        BinOp::BitXor => IntOp::BitXor,
                        BinOp::BitOr => IntOp::BitOr,
                        _ => unreachable!(),
                    };
                    let ovf = self.int_overflow(&common);
                    self.emit(InstructionV2::IntOpAt {
                        ty: ir_ty,
                        op: iop,
                        overflow: ovf,
                        source: self.span(span),
                    });
                    if let Some((bits, signed)) = common.bitint_width() {
                        self.emit_bitint_mask(bits, signed, span);
                    }
                }
                Ok(common)
            }
        }
    }
}

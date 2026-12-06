use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn emit_chan_expr(&mut self, expr: &Expr, _target_ty: &GoType) -> Go1Result<()> {
        match &expr.kind {
            ExprKind::ChanMake { chan_ty, cap } => {
                let i64_id = self.env.table.i64_id();
                if let Some(c) = cap {
                    let cty = c.ty.clone().unwrap_or(GoType::Int);
                    self.emit_expr(c, &cty)?;
                } else {
                    self.emit(InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0,
                    });
                }
                let cir = self.env.intern_ir(chan_ty);
                self.emit(InstructionV2::ChanMakeAt {
                    chan_ty: cir,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::ChanRecv {
                chan,
                chan_ty,
                checked,
            } => {
                self.emit_expr(chan, chan_ty)?;
                let u = self.emit_unwrap_to_underlying(chan_ty);
                let cir = self.env.intern_ir(&u);
                self.emit(InstructionV2::ChanRecvAt {
                    chan_ty: cir,
                    checked: *checked,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

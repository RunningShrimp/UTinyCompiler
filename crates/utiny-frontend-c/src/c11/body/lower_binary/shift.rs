use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn lower_shift(
        &mut self,
        op: BinOp,
        lty: &C11Type,
        rty: &C11Type,
        left: &Expr,
        right: &Expr,
        spilled_left: Option<usize>,
        spilled_right: Option<usize>,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        if !lty.is_integer() || !rty.is_integer() {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "shift requires integer operands",
            ));
        }
        let pl = lty.integer_promotion(self.env);
        let pr = rty.integer_promotion(self.env);
        self.reject_int128_compute(&pl, span);
        let r_tmp = if let Some(sr) = spilled_right {
            sr
        } else {
            let s = self.alloc_slot(rty, right.span())?;
            self.emit(InstructionV2::StoreLocal(s));
            s
        };
        if let Some(sl) = spilled_left {
            self.emit(InstructionV2::LoadLocal(sl));
        }
        self.emit_implicit_convert(lty, &pl, &left.span())?;
        self.emit(InstructionV2::LoadLocal(r_tmp));
        self.emit_implicit_convert(rty, &pr, &right.span())?;
        let ir_ty = self.env.intern_ir(&pl);
        let ovf = self.int_overflow(&pl);
        self.emit(InstructionV2::IntOpAt {
            ty: ir_ty,
            op: if op == BinOp::Shl {
                IntOp::Shl
            } else {
                IntOp::Shr
            },
            overflow: ovf,
            source: self.span(span),
        });
        Ok(pl)
    }
}

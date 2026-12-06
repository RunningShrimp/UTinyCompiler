use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn lower_func_ptr_compare(
        &mut self,
        op: BinOp,
        lty: &C11Type,
        rty: &C11Type,
        spilled_left: Option<usize>,
        spilled_right: Option<usize>,
        span: &Range<usize>,
    ) -> C11Result<Option<C11Type>> {
        if !(matches!(op, BinOp::Eq | BinOp::Ne)
            && ((matches!(lty, C11Type::FuncPtr { .. }) && matches!(rty, C11Type::FuncPtr { .. }))
                || (matches!(lty, C11Type::FuncPtr { .. })
                    && matches!(rty, C11Type::Pointer { target, .. } if **target == C11Type::Void))
                || (matches!(rty, C11Type::FuncPtr { .. })
                    && matches!(lty, C11Type::Pointer { target, .. } if **target == C11Type::Void))))
        {
            return Ok(None);
        }
        if let (Some(sl), Some(sr)) = (spilled_left, spilled_right) {
            self.emit(InstructionV2::LoadLocal(sl));
            self.emit(InstructionV2::LoadLocal(sr));
        }
        let fp_ty = if matches!(lty, C11Type::FuncPtr { .. }) {
            lty
        } else {
            rty
        };
        let fp_ir = self.env.intern_ir(fp_ty);
        if matches!(lty, C11Type::FuncPtr { .. }) && matches!(rty, C11Type::FuncPtr { .. }) {
            // Both operands are already FuncPtr of compatible type
        } else if matches!(lty, C11Type::FuncPtr { .. }) {
            // Stack: [fp, void_null] -> replace void_null with ConstNull(fp_ir)
            self.emit(InstructionV2::Drop);
            self.emit(InstructionV2::ConstNull(fp_ir));
        } else {
            // Stack: [void_null, fp] -> spill fp, drop void_null, push ConstNull(fp_ir), load fp
            let tmp = self.alloc_slot(fp_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(tmp));
            self.emit(InstructionV2::Drop);
            self.emit(InstructionV2::ConstNull(fp_ir));
            self.emit(InstructionV2::LoadLocal(tmp));
        }
        let bool_id = self.env.table.bool_id();
        let i32_id = self.env.table.i32_id();
        self.emit(InstructionV2::CompareAt {
            ty: fp_ir,
            op: if op == BinOp::Eq {
                CompareOpV2::Eq
            } else {
                CompareOpV2::Ne
            },
            source: self.span(span),
        });
        self.emit(InstructionV2::CastAt {
            from: bool_id,
            to: i32_id,
            mode: CastMode::BoolToInt,
            source: self.span(span),
        });
        Ok(Some(C11Type::Int))
    }
}

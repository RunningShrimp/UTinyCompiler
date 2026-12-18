use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn lower_func_ptr_compare(
        &mut self,
        op: BinOp,
        left: &Expr,
        lty: &C11Type,
        right: &Expr,
        rty: &C11Type,
        spilled_left: Option<usize>,
        spilled_right: Option<usize>,
        span: &Range<usize>,
    ) -> C11Result<Option<C11Type>> {
        // W9-B (C11 6.5.9): the integer constant `0` is a null-pointer
        // constant, so a function pointer compares against it like against
        // `(void *)0` — clang 21.1.8 gnu11 accepts both silently.
        let left_null_const = lty.is_integer() && left.const_int_value(self.env) == Some(0);
        let right_null_const = rty.is_integer() && right.const_int_value(self.env) == Some(0);
        if !(matches!(op, BinOp::Eq | BinOp::Ne)
            && ((matches!(lty, C11Type::FuncPtr { .. }) && matches!(rty, C11Type::FuncPtr { .. }))
                || (matches!(lty, C11Type::FuncPtr { .. })
                    && matches!(rty, C11Type::Pointer { target, .. } if **target == C11Type::Void))
                || (matches!(rty, C11Type::FuncPtr { .. })
                    && matches!(lty, C11Type::Pointer { target, .. } if **target == C11Type::Void))
                || (matches!(lty, C11Type::FuncPtr { .. }) && right_null_const)
                || (matches!(rty, C11Type::FuncPtr { .. }) && left_null_const)))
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
            // Stack: [fp, null-shaped right] -> replace it with ConstNull(fp_ir)
            self.emit(InstructionV2::Drop);
            self.emit(InstructionV2::ConstNull(fp_ir));
        } else {
            // Stack: [null-shaped left, fp] -> spill fp, drop left, push ConstNull(fp_ir), load fp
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

use super::void_ptr_step_fn::VoidStepKind;
use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn lower_pointer_binary(
        &mut self,
        op: BinOp,
        lty: &C11Type,
        rty: &C11Type,
        left: &Expr,
        right: &Expr,
        spilled_left: Option<usize>,
        spilled_right: Option<usize>,
        span: &Range<usize>,
    ) -> C11Result<Option<C11Type>> {
        if !(matches!(lty, C11Type::Pointer { .. } | C11Type::Nullptr)
            || matches!(rty, C11Type::Pointer { .. } | C11Type::Nullptr))
        {
            return Ok(None);
        }
        if let (Some(sl), Some(sr)) = (spilled_left, spilled_right) {
            self.emit(InstructionV2::LoadLocal(sl));
            self.emit(InstructionV2::LoadLocal(sr));
        }
        match op {
            BinOp::Add if matches!(lty, C11Type::Pointer { .. }) && rty.is_integer() => {
                if self.void_ptr_needs_rejection(lty) {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-PTR-ARITH",
                        "type_check",
                        "pointer arithmetic is disallowed on void*",
                    ));
                }
                if self.void_arith_allowed(lty) {
                    return self
                        .lower_void_step(VoidStepKind::Add, lty, rty, left, right, span)
                        .map(Some);
                }
                let pir = self.env.intern_ir(lty);
                self.emit(InstructionV2::PtrAddAt {
                    ptr_ty: pir,
                    source: self.span(span),
                });
                Ok(Some(lty.clone()))
            }
            BinOp::Add if matches!(rty, C11Type::Pointer { .. }) && lty.is_integer() => {
                // C11 6.5.6: i + p is equivalent to p + i.
                if self.void_ptr_needs_rejection(rty) {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-PTR-ARITH",
                        "type_check",
                        "pointer arithmetic is disallowed on void*",
                    ));
                }
                if self.void_arith_allowed(rty) {
                    return self
                        .lower_void_step(VoidStepKind::AddRev, rty, lty, left, right, span)
                        .map(Some);
                }
                let lslot = self.alloc_slot(lty, left.span())?;
                self.emit(InstructionV2::StoreLocal(lslot));
                let rslot = self.alloc_slot(rty, right.span())?;
                self.emit(InstructionV2::StoreLocal(rslot));
                self.emit(InstructionV2::LoadLocal(rslot));
                self.emit(InstructionV2::LoadLocal(lslot));
                let pir = self.env.intern_ir(rty);
                self.emit(InstructionV2::PtrAddAt {
                    ptr_ty: pir,
                    source: self.span(span),
                });
                Ok(Some(rty.clone()))
            }
            BinOp::Sub if matches!(lty, C11Type::Pointer { .. }) && rty.is_integer() => {
                if self.void_ptr_needs_rejection(lty) {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-PTR-ARITH",
                        "type_check",
                        "pointer arithmetic is disallowed on void*",
                    ));
                }
                if self.void_arith_allowed(lty) {
                    return self
                        .lower_void_step(VoidStepKind::Sub, lty, rty, left, right, span)
                        .map(Some);
                }
                let pir = self.env.intern_ir(lty);
                let r_ir = self.env.intern_ir(rty);
                let i64_id = self.env.table.i64_id();
                if r_ir != i64_id {
                    self.emit(InstructionV2::CastAt {
                        from: r_ir,
                        to: i64_id,
                        mode: CastMode::IntToInt,
                        source: self.span(&right.span()),
                    });
                }
                self.emit(InstructionV2::IntOpAt {
                    ty: i64_id,
                    op: IntOp::Neg,
                    overflow: OverflowMode::Checked,
                    source: self.span(span),
                });
                self.emit(InstructionV2::PtrAddAt {
                    ptr_ty: pir,
                    source: self.span(span),
                });
                Ok(Some(lty.clone()))
            }
            BinOp::Sub
                if matches!(lty, C11Type::Pointer { .. })
                    && matches!(rty, C11Type::Pointer { .. }) =>
            {
                if self.void_ptr_needs_rejection(lty) {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-PTR-ARITH",
                        "type_check",
                        "cannot subtract void* pointers",
                    ));
                }
                if self.void_arith_allowed(lty) {
                    return self
                        .lower_void_ptr_diff(lty, rty, left, right, span)
                        .map(Some);
                }
                let pir = self.env.intern_ir(lty);
                let rir = self.env.intern_ir(rty);
                if pir != rir {
                    self.emit(InstructionV2::CastAt {
                        from: rir,
                        to: pir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                }
                self.emit(InstructionV2::PtrDiffAt {
                    ptr_ty: pir,
                    source: self.span(span),
                });
                Ok(Some(C11Type::Long))
            }
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let mut cmp_ir = self.env.intern_ir(lty);
                let rir = self.env.intern_ir(rty);
                if matches!(lty, C11Type::Pointer { .. } | C11Type::Nullptr)
                    && rty.is_integer()
                    && right.const_int_value(self.env) == Some(0)
                {
                    self.emit(InstructionV2::Drop);
                    self.emit(InstructionV2::ConstNull(cmp_ir));
                } else if matches!(rty, C11Type::Pointer { .. } | C11Type::Nullptr)
                    && lty.is_integer()
                    && left.const_int_value(self.env) == Some(0)
                {
                    let rslot = self.alloc_slot(rty, right.span())?;
                    self.emit(InstructionV2::StoreLocal(rslot));
                    self.emit(InstructionV2::Drop);
                    self.emit(InstructionV2::ConstNull(rir));
                    self.emit(InstructionV2::LoadLocal(rslot));
                    cmp_ir = rir;
                } else if cmp_ir != rir {
                    self.emit(InstructionV2::CastAt {
                        from: rir,
                        to: cmp_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                }
                let cmp = match op {
                    BinOp::Eq => CompareOpV2::Eq,
                    BinOp::Ne => CompareOpV2::Ne,
                    BinOp::Lt => CompareOpV2::Lt,
                    BinOp::Le => CompareOpV2::Le,
                    BinOp::Gt => CompareOpV2::Gt,
                    BinOp::Ge => CompareOpV2::Ge,
                    _ => unreachable!(),
                };
                let bool_id = self.env.table.bool_id();
                let i32_id = self.env.table.i32_id();
                self.emit(InstructionV2::CompareAt {
                    ty: cmp_ir,
                    op: cmp,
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
            _ => Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-PTR-ARITH",
                "type_check",
                "invalid binary operator on pointer operands",
            )),
        }
    }
}

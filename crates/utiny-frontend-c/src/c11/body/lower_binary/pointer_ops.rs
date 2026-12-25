use super::void_ptr_step_fn::VoidStepKind;
use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// r14 card 4c: an enum subscript / pointer-arithmetic index is a
    /// wrapper type (`UnwrapNamed`); the IR integer-operand rules need the
    /// underlying integer, so unwrap it on the stack top.
    pub(in crate::c11::body) fn normalize_index_type(
        &mut self,
        ty: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let stripped = ty.strip_aligned();
        if let C11Type::Enum(_) = stripped {
            let enum_ty = stripped.clone();
            let under = self.env.unwrap_enum(&enum_ty).clone();
            self.emit_unwrap_enum(&enum_ty, &under);
            if under.strip_aligned() == &C11Type::Bool {
                self.emit_implicit_arithmetic_convert(&under, &C11Type::Int, span)?;
                Ok(C11Type::Int)
            } else {
                Ok(under)
            }
        } else if stripped == &C11Type::Bool {
            self.emit_implicit_arithmetic_convert(stripped, &C11Type::Int, span)?;
            Ok(C11Type::Int)
        } else {
            Ok(ty.clone())
        }
    }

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
        self.reject_i128_ptr_arith(op, lty, rty, span)?;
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
                let _ = self.normalize_index_type(rty, &right.span())?;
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
                // Stack is [left integer, right pointer]: pop the pointer
                // first, then the integer, and reload [pointer, index].
                let rslot = self.alloc_slot(rty, right.span())?;
                self.emit(InstructionV2::StoreLocal(rslot));
                let lslot = self.alloc_slot(lty, left.span())?;
                self.emit(InstructionV2::StoreLocal(lslot));
                self.emit(InstructionV2::LoadLocal(rslot));
                self.emit(InstructionV2::LoadLocal(lslot));
                let pir = self.env.intern_ir(rty);
                let _ = self.normalize_index_type(lty, &left.span())?;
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
                let eff_rty = self.normalize_index_type(rty, &right.span())?;
                let r_ir = self.env.intern_ir(&eff_rty);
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
                let ordering = matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge);
                // r14 card 4b: a `void *` IR type has allow_arithmetic = false, so
                // an ordering comparison casts void pointers to the same-qualified
                // `unsigned char *` comparison type (the kernel's memory_contains).
                let arith_ptr = |ty: &C11Type| -> C11Type {
                    match ty.strip_aligned() {
                        C11Type::Pointer { target, quals } if matches!(**target, C11Type::Void) => {
                            C11Type::Pointer {
                                target: Box::new(C11Type::UChar),
                                quals: *quals,
                            }
                        }
                        other => other.clone(),
                    }
                };
                let l_eff = if ordering && matches!(lty, C11Type::Pointer { .. }) {
                    arith_ptr(lty)
                } else {
                    lty.clone()
                };
                let r_eff = if ordering && matches!(rty, C11Type::Pointer { .. }) {
                    arith_ptr(rty)
                } else {
                    rty.clone()
                };
                let mut cmp_ir = self.env.intern_ir(&l_eff);
                let lir = self.env.intern_ir(lty);
                let rir = self.env.intern_ir(rty);
                if matches!(lty, C11Type::Pointer { .. } | C11Type::Nullptr)
                    && rty.is_integer()
                    && right.const_int_value(self.env) == Some(0)
                {
                    self.emit(InstructionV2::Drop);
                    if cmp_ir != lir {
                        self.emit(InstructionV2::CastAt {
                            from: lir,
                            to: cmp_ir,
                            mode: CastMode::PtrToPtr,
                            source: self.span(span),
                        });
                    }
                    self.emit(InstructionV2::ConstNull(cmp_ir));
                } else if matches!(rty, C11Type::Pointer { .. } | C11Type::Nullptr)
                    && lty.is_integer()
                    && left.const_int_value(self.env) == Some(0)
                {
                    let target_ir = self.env.intern_ir(&r_eff);
                    let rslot = self.alloc_slot(rty, right.span())?;
                    self.emit(InstructionV2::StoreLocal(rslot));
                    self.emit(InstructionV2::Drop);
                    self.emit(InstructionV2::ConstNull(target_ir));
                    self.emit(InstructionV2::LoadLocal(rslot));
                    if target_ir != rir {
                        self.emit(InstructionV2::CastAt {
                            from: rir,
                            to: target_ir,
                            mode: CastMode::PtrToPtr,
                            source: self.span(span),
                        });
                    }
                    cmp_ir = target_ir;
                } else if cmp_ir != lir || cmp_ir != rir {
                    let rslot = self.alloc_slot(rty, right.span())?;
                    self.emit(InstructionV2::StoreLocal(rslot));
                    if cmp_ir != lir {
                        self.emit(InstructionV2::CastAt {
                            from: lir,
                            to: cmp_ir,
                            mode: CastMode::PtrToPtr,
                            source: self.span(span),
                        });
                    }
                    self.emit(InstructionV2::LoadLocal(rslot));
                    if cmp_ir != rir {
                        self.emit(InstructionV2::CastAt {
                            from: rir,
                            to: cmp_ir,
                            mode: CastMode::PtrToPtr,
                            source: self.span(span),
                        });
                    }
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

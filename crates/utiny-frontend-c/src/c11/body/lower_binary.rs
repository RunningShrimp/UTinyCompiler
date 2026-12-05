use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_binary(
        &mut self,
        op: BinOp,
        left: &Expr,
        right: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let lty = self.lower_expr_decayed(left)?;
        let spilled_left = if self.current.is_some() && right.can_branch() && !lty.is_poisoned() {
            let slot = self.alloc_slot(&lty, left.span())?;
            self.emit(InstructionV2::StoreLocal(slot));
            Some(slot)
        } else {
            None
        };
        let rty = self.lower_expr_decayed(right)?;
        if lty.is_poisoned() || rty.is_poisoned() {
            self.record_suppressed_once();
            return Ok(C11Type::Error);
        }
        let spilled_right = if spilled_left.is_some() {
            let slot = self.alloc_slot(&rty, right.span())?;
            self.emit(InstructionV2::StoreLocal(slot));
            Some(slot)
        } else {
            None
        };

        if matches!(op, BinOp::Eq | BinOp::Ne)
            && ((matches!(lty, C11Type::FuncPtr { .. }) && matches!(rty, C11Type::FuncPtr { .. }))
                || (matches!(lty, C11Type::FuncPtr { .. })
                    && matches!(&rty, C11Type::Pointer { target, .. } if **target == C11Type::Void))
                || (matches!(rty, C11Type::FuncPtr { .. })
                    && matches!(&lty, C11Type::Pointer { target, .. } if **target == C11Type::Void)))
        {
            if let (Some(sl), Some(sr)) = (spilled_left, spilled_right) {
                self.emit(InstructionV2::LoadLocal(sl));
                self.emit(InstructionV2::LoadLocal(sr));
            }
            let fp_ty = if matches!(lty, C11Type::FuncPtr { .. }) {
                &lty
            } else {
                &rty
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
            return Ok(C11Type::Int);
        }

        if matches!(lty, C11Type::Pointer { .. } | C11Type::Nullptr)
            || matches!(rty, C11Type::Pointer { .. } | C11Type::Nullptr)
        {
            if let (Some(sl), Some(sr)) = (spilled_left, spilled_right) {
                self.emit(InstructionV2::LoadLocal(sl));
                self.emit(InstructionV2::LoadLocal(sr));
            }
            match op {
                BinOp::Add if matches!(lty, C11Type::Pointer { .. }) && rty.is_integer() => {
                    if matches!(&lty, C11Type::Pointer { target, .. } if **target == C11Type::Void)
                    {
                        return Err(c11_error(
                            self.file,
                            span.clone(),
                            "E-TYPE-PTR-ARITH",
                            "type_check",
                            "pointer arithmetic is disallowed on void*",
                        ));
                    }
                    let pir = self.env.intern_ir(&lty);
                    self.emit(InstructionV2::PtrAddAt {
                        ptr_ty: pir,
                        source: self.span(span),
                    });
                    return Ok(lty);
                }
                BinOp::Sub if matches!(lty, C11Type::Pointer { .. }) && rty.is_integer() => {
                    if matches!(&lty, C11Type::Pointer { target, .. } if **target == C11Type::Void)
                    {
                        return Err(c11_error(
                            self.file,
                            span.clone(),
                            "E-TYPE-PTR-ARITH",
                            "type_check",
                            "pointer arithmetic is disallowed on void*",
                        ));
                    }
                    let pir = self.env.intern_ir(&lty);
                    let r_ir = self.env.intern_ir(&rty);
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
                    return Ok(lty);
                }
                BinOp::Sub
                    if matches!(lty, C11Type::Pointer { .. })
                        && matches!(rty, C11Type::Pointer { .. }) =>
                {
                    if matches!(&lty, C11Type::Pointer { target, .. } if **target == C11Type::Void)
                    {
                        return Err(c11_error(
                            self.file,
                            span.clone(),
                            "E-TYPE-PTR-ARITH",
                            "type_check",
                            "cannot subtract void* pointers",
                        ));
                    }
                    let pir = self.env.intern_ir(&lty);
                    let rir = self.env.intern_ir(&rty);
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
                    return Ok(C11Type::Long);
                }
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                    let mut cmp_ir = self.env.intern_ir(&lty);
                    let rir = self.env.intern_ir(&rty);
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
                        let rslot = self.alloc_slot(&rty, right.span())?;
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
                    return Ok(C11Type::Int);
                }
                _ => {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-PTR-ARITH",
                        "type_check",
                        "invalid binary operator on pointer operands",
                    ));
                }
            }
        }

        if matches!(op, BinOp::Shl | BinOp::Shr) {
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
            let r_tmp = if let Some(sr) = spilled_right {
                sr
            } else {
                let s = self.alloc_slot(&rty, right.span())?;
                self.emit(InstructionV2::StoreLocal(s));
                s
            };
            if let Some(sl) = spilled_left {
                self.emit(InstructionV2::LoadLocal(sl));
            }
            self.emit_implicit_convert(&lty, &pl, &left.span())?;
            self.emit(InstructionV2::LoadLocal(r_tmp));
            self.emit_implicit_convert(&rty, &pr, &right.span())?;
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
            return Ok(pl);
        }

        if matches!(
            op,
            BinOp::Rem | BinOp::BitAnd | BinOp::BitXor | BinOp::BitOr
        ) && (!lty.is_integer() || !rty.is_integer())
        {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "operator requires integer operands",
            ));
        }
        if !lty.is_arithmetic() || !rty.is_arithmetic() {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "operator requires arithmetic operands",
            ));
        }

        let common = C11Type::usual_arith_conv(&lty, &rty, self.env);
        // 1. Static divide/remainder by constant zero -> E-CHECK-DIV-ZERO
        if matches!(op, BinOp::Div | BinOp::Rem)
            && common.is_integer()
            && right.const_int_value(self.env) == Some(0)
        {
            let mut err = c11_error(
                self.file,
                span.clone(),
                "E-CHECK-DIV-ZERO",
                "type_check",
                "compile-time integer division or remainder by zero",
            );
            err.anchor = Some(format!("fn:{}/div_zero:{}", self.function, span.start));
            if self.in_recovery_mode() {
                self.push_diag(err);
            } else {
                return Err(err);
            }
        }
        // 2. Static signed constant integer overflow -> E-CHECK-CONST-OVERFLOW
        if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul) {
            if let (Some((cw, true)), Some(lv), Some(rv)) = (
                common.int_info(self.env),
                left.const_int_value(self.env),
                right.const_int_value(self.env),
            ) {
                let exact = match op {
                    BinOp::Add => lv.checked_add(rv),
                    BinOp::Sub => lv.checked_sub(rv),
                    BinOp::Mul => lv.checked_mul(rv),
                    _ => None,
                };
                let (min, max) = int_width_bounds(cw.bits(), true);
                if exact.is_none_or(|v| v < min || v > max) {
                    let cname = self.env.display_name(&common);
                    let mut err = c11_error(
                        self.file,
                        span.clone(),
                        "E-CHECK-CONST-OVERFLOW",
                        "type_check",
                        format!("constant integer expression overflows signed type `{cname}`"),
                    );
                    err.anchor = Some(format!("fn:{}/const_ovf:{}", self.function, span.start));
                    if self.in_recovery_mode() {
                        self.push_diag(err);
                    } else {
                        return Err(err);
                    }
                }
            }
        }
        // 3. Signed vs unsigned comparison warning -> W-C11-SIGN-COMPARE (non-negative literals exempt)
        if matches!(
            op,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
        ) && self.in_recovery_mode()
        {
            if let (Some((_, ls)), Some((_, rs))) = (lty.int_info(self.env), rty.int_info(self.env))
            {
                if ls != rs && lty != C11Type::Bool && rty != C11Type::Bool {
                    let signed_nonneg_lit = if ls {
                        left.const_int_value(self.env).is_some_and(|v| v >= 0)
                    } else {
                        right.const_int_value(self.env).is_some_and(|v| v >= 0)
                    };
                    if !signed_nonneg_lit {
                        let ls_name = self.env.display_name(&lty);
                        let rs_name = self.env.display_name(&rty);
                        let mut w = Diagnostic::warning_with_span(
                            "W-C11-SIGN-COMPARE",
                            "type_check",
                            format!(
                                "comparison between signed and unsigned integer types (`{ls_name}` and `{rs_name}`)"
                            ),
                            self.span(span),
                            "convert both operands to the same signedness explicitly",
                        );
                        w.anchor = Some(format!("fn:{}/sign_cmp:{}", self.function, span.start));
                        self.push_warning(w);
                    }
                }
            }
        }
        if matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge) && common.is_complex() {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "ordering comparison is not defined on complex numbers",
            ));
        }

        if let (Some(sl), Some(sr)) = (spilled_left, spilled_right) {
            self.emit(InstructionV2::LoadLocal(sl));
            self.emit_implicit_convert(&lty, &common, &left.span())?;
            self.emit(InstructionV2::LoadLocal(sr));
            self.emit_implicit_convert(&rty, &common, &right.span())?;
        } else if lty != common {
            let sr = self.alloc_slot(&rty, right.span())?;
            self.emit(InstructionV2::StoreLocal(sr));
            self.emit_implicit_convert(&lty, &common, &left.span())?;
            self.emit(InstructionV2::LoadLocal(sr));
            self.emit_implicit_convert(&rty, &common, &right.span())?;
        } else {
            self.emit_implicit_convert(&rty, &common, &right.span())?;
        }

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

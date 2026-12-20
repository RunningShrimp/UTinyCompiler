use super::*;

mod common_op;
mod func_ptr_compare;
mod pointer_ops;
mod shift;
mod void_ptr_step_fn;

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

        if let Some(ty) = self.lower_func_ptr_compare(
            op,
            left,
            &lty,
            right,
            &rty,
            spilled_left,
            spilled_right,
            span,
        )? {
            return Ok(ty);
        }
        if let Some(ty) = self.lower_pointer_binary(
            op,
            &lty,
            &rty,
            left,
            right,
            spilled_left,
            spilled_right,
            span,
        )? {
            return Ok(ty);
        }
        if matches!(op, BinOp::Shl | BinOp::Shr) {
            return self.lower_shift(
                op,
                &lty,
                &rty,
                left,
                right,
                spilled_left,
                spilled_right,
                span,
            );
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
        self.reject_int128_compute(&common, span);
        // 1. Static divide/remainder by constant zero -> E-CHECK-DIV-ZERO
        if self.const_dead == 0
            && matches!(op, BinOp::Div | BinOp::Rem)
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
        if self.const_dead == 0 && matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul) {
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

        self.emit_common_binary(op, common, span)
    }
}

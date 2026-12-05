use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn check_binary(
        &mut self,
        op: BinOp,
        op_span: Range<usize>,
        left: Expr,
        right: Expr,
    ) -> Go1Result<Expr> {
        let span = left.span.start..right.span.end;
        if left.is_poisoned() || right.is_poisoned() {
            let (lfp, lrec) = left.poison_info();
            let (rfp, rrec) = right.poison_info();
            let root_fp = lfp.or(rfp);
            if !(lrec || rrec) {
                self.record_suppressed(root_fp.as_deref());
            }
            return Ok(Expr::error_expr(span, root_fp, true));
        }
        if let (ExprKind::Const(lv), ExprKind::Const(rv)) = (&left.kind, &right.kind) {
            if left.ty.is_none() && right.ty.is_none() {
                let folded = fold_binary(op, lv, rv, self.cursor.file, &span)?;
                return Ok(Expr {
                    span,
                    ty: None,
                    multi: Vec::new(),
                    kind: ExprKind::Const(folded),
                });
            }
        }

        if matches!(op, BinOp::Shl | BinOp::Shr) {
            let lty = left.ty.clone().unwrap_or(GoType::Int);
            if !self.env.underlying(&lty).is_integer() {
                return Err(go1_error(
                    self.cursor.file,
                    left.span,
                    "E-TYPE-OPERATOR",
                    "type_check",
                    "shift left operand must be integer",
                ));
            }
            if left.ty.is_none() {
                self.check_assignable(&left, &lty, None, "E-TYPE-OPERATOR")?;
            }
            let rty = right.ty.clone().unwrap_or(GoType::Uint);
            if !self.env.underlying(&rty).is_integer() {
                return Err(go1_error(
                    self.cursor.file,
                    right.span,
                    "E-TYPE-OPERATOR",
                    "type_check",
                    "shift count must be integer",
                ));
            }
            if right.ty.is_none() {
                self.check_assignable(&right, &rty, None, "E-TYPE-OPERATOR")?;
            }
            return Ok(Expr {
                span,
                ty: Some(lty),
                multi: Vec::new(),
                kind: ExprKind::Binary {
                    op,
                    op_span,
                    left: Box::new(left),
                    right: Box::new(right),
                },
            });
        }

        // Reject Go pointer arithmetic explicitly with E-TYPE-PTR-ARITH
        if matches!(
            op,
            BinOp::Add
                | BinOp::Sub
                | BinOp::Mul
                | BinOp::Div
                | BinOp::Rem
                | BinOp::Lt
                | BinOp::Le
                | BinOp::Gt
                | BinOp::Ge
        ) && (left
            .ty
            .as_ref()
            .is_some_and(|t| matches!(self.env.underlying(t), GoType::Pointer(_)))
            || right
                .ty
                .as_ref()
                .is_some_and(|t| matches!(self.env.underlying(t), GoType::Pointer(_))))
        {
            return Err(go1_error(
                self.cursor.file,
                span,
                "E-TYPE-PTR-ARITH",
                "type_check",
                "Go does not allow pointer arithmetic or ordering comparisons",
            ));
        }

        let common = match (&left.ty, &right.ty) {
            (Some(lt), Some(rt)) => {
                if lt != rt {
                    return Err(type_mismatch(
                        self.cursor.file,
                        right.span,
                        "E-TYPE-OPERATOR",
                        lt,
                        rt,
                        self.env,
                        "go1/0.2.operator.exact-type",
                        "type.operator.exact",
                    ));
                }
                lt.clone()
            }
            (Some(lt), None) => {
                self.check_assignable(&right, lt, None, "E-TYPE-OPERATOR")?;
                lt.clone()
            }
            (None, Some(rt)) => {
                self.check_assignable(&left, rt, None, "E-TYPE-OPERATOR")?;
                rt.clone()
            }
            (None, None) => unreachable!(),
        };

        if matches!(op, BinOp::Div | BinOp::Rem)
            && matches!(&right.kind, ExprKind::Const(v) if is_const_zero(v))
        {
            return Err(go1_error(
                self.cursor.file,
                right.span,
                "E-CHECK-DIV-ZERO",
                "type_check",
                "division by constant zero",
            ));
        }

        let under = self.env.underlying(&common);
        let result_ty = match op {
            BinOp::And | BinOp::Or => {
                if *under != GoType::Bool {
                    return Err(type_mismatch(
                        self.cursor.file,
                        span,
                        "E-TYPE-OPERATOR",
                        &GoType::Bool,
                        &common,
                        self.env,
                        "go1/0.2.operator.bool",
                        "type.operator.bool",
                    ));
                }
                common.clone()
            }
            BinOp::Eq | BinOp::Ne => {
                let nil_ref_cmp = matches!(
                    under,
                    GoType::Slice(_) | GoType::Map(_, _) | GoType::Func { .. }
                ) && (matches!(left.kind, ExprKind::Const(ConstValue::Nil))
                    || matches!(right.kind, ExprKind::Const(ConstValue::Nil)));
                if !nil_ref_cmp && !self.env.is_comparable(&common) {
                    return Err(go1_error(
                        self.cursor.file,
                        span,
                        "E-TYPE-NOT-COMPARABLE",
                        "type_check",
                        format!("type {} is not comparable", self.env.display_name(&common)),
                    ));
                }
                GoType::Bool
            }
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                if !(under.is_integer() || under.is_float() || *under == GoType::String) {
                    return Err(go1_error(
                        self.cursor.file,
                        span,
                        "E-TYPE-OPERATOR",
                        "type_check",
                        format!(
                            "ordering comparison not defined on {}",
                            self.env.display_name(&common)
                        ),
                    ));
                }
                GoType::Bool
            }
            BinOp::Add if *under == GoType::String => common.clone(),
            BinOp::Rem | BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::BitClear => {
                if !under.is_integer() {
                    return Err(go1_error(
                        self.cursor.file,
                        span,
                        "E-TYPE-OPERATOR",
                        "type_check",
                        format!(
                            "operator requires integer operands, found {}",
                            self.env.display_name(&common)
                        ),
                    ));
                }
                common.clone()
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => {
                if !under.is_numeric() {
                    return Err(go1_error(
                        self.cursor.file,
                        span,
                        "E-TYPE-OPERATOR",
                        "type_check",
                        format!(
                            "arithmetic operator requires numeric operands, found {}",
                            self.env.display_name(&common)
                        ),
                    ));
                }
                common.clone()
            }
            BinOp::Shl | BinOp::Shr => unreachable!(),
        };

        Ok(Expr {
            span,
            ty: Some(result_ty),
            multi: Vec::new(),
            kind: ExprKind::Binary {
                op,
                op_span,
                left: Box::new(left),
                right: Box::new(right),
            },
        })
    }

    pub(super) fn resolve_expr_type(
        &mut self,
        expr: &Expr,
        expected: Option<&GoType>,
    ) -> Go1Result<GoType> {
        let target = expected.cloned().unwrap_or_else(|| expr.concrete_ty());
        self.check_assignable(expr, &target, None, "E-TYPE-ASSIGN")?;
        Ok(target)
    }
}

use super::*;

// ============================================================================
// Unary / binary / assignment operators
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn binary_numeric(
        &mut self,
        op: BinOp,
        l: CheckedExpr,
        r: CheckedExpr,
        span: &Span,
    ) -> CheckedExpr {
        // String comparisons and concatenation
        let l_is_str =
            matches!(&l.ty, CppType::Class(cn) if cn == "std::string" || cn == "std::string_view");
        let r_is_str =
            matches!(&r.ty, CppType::Class(cn) if cn == "std::string" || cn == "std::string_view");
        if l_is_str || r_is_str {
            let l2 = if l_is_str {
                l
            } else {
                self.to_string_type(l, span)
            };
            let r2 = if r_is_str {
                r
            } else {
                self.to_string_type(r, span)
            };
            let (result_ty, op_kind) = match op {
                BinOp::Add => (
                    CppType::Class("std::string".to_owned()),
                    StlCallOp::StrConcat,
                ),
                BinOp::Eq => (CppType::Bool, StlCallOp::StrEq),
                BinOp::Ne => (CppType::Bool, StlCallOp::StrNe),
                BinOp::Lt => (CppType::Bool, StlCallOp::StrLt),
                BinOp::Le => (CppType::Bool, StlCallOp::StrLe),
                BinOp::Gt => (CppType::Bool, StlCallOp::StrGt),
                BinOp::Ge => (CppType::Bool, StlCallOp::StrGe),
                _ => {
                    self.err(
                        "E-CPP-BIND",
                        span,
                        format!("unsupported operator for std::string operands: {op:?}"),
                        "use +, ==, !=, <, <=, >, >= with strings",
                    );
                    return self.error_expr(span);
                }
            };
            return CheckedExpr {
                kind: CheckedExprKind::StlOp {
                    op: op_kind,
                    args: vec![l2, r2],
                },
                ty: result_ty,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        // Division by zero
        if matches!(op, BinOp::Div | BinOp::Mod) {
            if let CheckedExprKind::IntLit(0) = r.kind {
                self.err(
                    "E-CPP-DIV-ZERO",
                    span,
                    "division by compile-time constant zero",
                    "ensure the divisor is non-zero",
                );
            }
        }
        // Signed/unsigned comparison warning
        if matches!(
            op,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
        ) {
            let l_unsigned = l.ty.is_unsigned_int();
            let r_unsigned = r.ty.is_unsigned_int();
            let l_signed = l.ty.is_signed_int();
            let r_signed = r.ty.is_signed_int();
            let literal_nonneg = matches!(r.kind, CheckedExprKind::IntLit(v) if v >= 0)
                || matches!(l.kind, CheckedExprKind::IntLit(v) if v >= 0);
            if ((l_signed && r_unsigned) || (l_unsigned && r_signed)) && !literal_nonneg {
                self.warn(
                    "W-CPP-SIGN-COMPARE",
                    span,
                    "comparison between signed and unsigned integer expressions",
                    "cast one operand to match the other's signedness",
                );
            }
        }
        // Pointer comparisons / nullptr
        if matches!(op, BinOp::Eq | BinOp::Ne)
            && (matches!(r.ty, CppType::NullptrT) || matches!(l.ty, CppType::NullptrT))
        {
            return CheckedExpr {
                kind: CheckedExprKind::Binary {
                    op,
                    lhs: Box::new(l),
                    rhs: Box::new(r),
                },
                ty: CppType::Bool,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        // Pointer arithmetic
        if let CppType::Pointer { .. } = l.ty {
            if r.ty.is_int() && matches!(op, BinOp::Add | BinOp::Sub) {
                let ty = l.ty.clone();
                return CheckedExpr {
                    kind: CheckedExprKind::Binary {
                        op,
                        lhs: Box::new(l),
                        rhs: Box::new(r),
                    },
                    ty,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
            if matches!(
                op,
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
            ) {
                return CheckedExpr {
                    kind: CheckedExprKind::Binary {
                        op,
                        lhs: Box::new(l),
                        rhs: Box::new(r),
                    },
                    ty: CppType::Bool,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
        }
        let rt = common_type(&l.ty, &r.ty);
        let is_cmp = matches!(
            op,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
        );
        let result_ty = if is_cmp { CppType::Bool } else { rt.clone() };
        let l = self.convert(l, &rt, span);
        let r = self.convert(r, &rt, span);
        CheckedExpr {
            kind: CheckedExprKind::Binary {
                op,
                lhs: Box::new(l),
                rhs: Box::new(r),
            },
            ty: result_ty,
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }

    pub(crate) fn assign(
        &mut self,
        op: AssignOp,
        lhs: &Expr,
        rhs: &Expr,
        span: &Span,
    ) -> CheckedExpr {
        let l = self.expr(lhs);
        let r = self.expr(rhs);
        // Stream insertion is not assignment
        if !self.check_lvalue_write(&l, span) {
            return self.error_expr(span);
        }
        let r = self.convert(r, &l.ty.clone(), &rhs.span);
        // Narrowing warning on simple assignment
        if op == AssignOp::Assign {
            self.check_narrowing(&r, &l.ty, span);
            // Reset moved-from state on assignment
            if let CheckedExprKind::Var(n) = &l.kind {
                if let Some(v) = self.lookup_mut(n) {
                    v.moved = false;
                    v.init = true;
                }
            }
        }
        // Class compound assignment via operator
        if matches!(l.ty, CppType::Class(_)) && op != AssignOp::Assign {
            let bin_op = match op {
                AssignOp::AddAssign => BinOp::Add,
                AssignOp::SubAssign => BinOp::Sub,
                AssignOp::MulAssign => BinOp::Mul,
                AssignOp::DivAssign => BinOp::Div,
                AssignOp::ModAssign => BinOp::Mod,
                AssignOp::BitAndAssign => BinOp::BitAnd,
                AssignOp::BitOrAssign => BinOp::BitOr,
                AssignOp::BitXorAssign => BinOp::BitXor,
                AssignOp::ShlAssign => BinOp::Shl,
                AssignOp::ShrAssign => BinOp::Shr,
                AssignOp::Assign => unreachable!(),
            };
            if let Some(c) = self.try_operator_binary(bin_op, l.clone(), r.clone(), span) {
                return c;
            }
        }
        let ty = l.ty.strip_ref().clone();
        CheckedExpr {
            kind: CheckedExprKind::Assign {
                op,
                lhs: Box::new(l),
                rhs: Box::new(r),
            },
            ty,
            cat: ValueCat::LValue,
            span: span.clone(),
        }
    }

    pub(crate) fn check_narrowing(&mut self, from_e: &CheckedExpr, to: &CppType, span: &Span) {
        let from = &from_e.ty;
        let narrowing = (from.is_float() && to.is_int())
            || (from.is_int() && to.is_int() && from.bit_width() > to.bit_width());
        if narrowing && !matches!(from_e.kind, CheckedExprKind::Cast { .. }) {
            self.warn(
                "W-CPP-IMPLICIT-NARROWING",
                span,
                format!(
                    "implicit conversion from '{}' to '{}' may lose precision",
                    from.display(),
                    to.display()
                ),
                "use `static_cast` to acknowledge the narrowing conversion",
            );
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum OpKindRef {
    Deref,
    Inc,
    Dec,
    #[allow(dead_code)]
    Call,
}

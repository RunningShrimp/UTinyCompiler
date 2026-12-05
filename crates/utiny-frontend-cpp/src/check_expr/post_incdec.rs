use super::*;

// ============================================================================
// Unary / binary / assignment operators
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn post_incdec(&mut self, is_inc: bool, inner: &Expr, span: &Span) -> CheckedExpr {
        let e = self.expr(inner);
        if !self.check_lvalue_write(&e, span) {
            return self.error_expr(span);
        }
        let ty = e.ty.clone();
        CheckedExpr {
            kind: CheckedExprKind::PostIncDec {
                is_inc,
                expr: Box::new(e),
            },
            ty,
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }

    pub(crate) fn check_lvalue_write(&mut self, e: &CheckedExpr, span: &Span) -> bool {
        if e.cat == ValueCat::PRValue {
            self.err(
                "E-CPP-BIND",
                span,
                "expression is not assignable (rvalue)",
                "assignment requires a modifiable lvalue on the left",
            );
            return false;
        }
        // const check
        if let CheckedExprKind::Var(n) = &e.kind {
            if let Some(v) = self.lookup(n) {
                if v.is_const {
                    self.err_rel(
                        "E-CPP-CONST-WRITE",
                        span,
                        format!("cannot assign to const variable '{n}'"),
                        "remove `const` from the declaration if mutation is intended",
                        vec![utiny_core::diagnostic::RelatedSpan::new(
                            self.s.file.to_owned(),
                            v.span.start,
                            v.span.end,
                            "declared const here".to_owned(),
                        )],
                    );
                    return false;
                }
            }
        }
        if let CheckedExprKind::FieldAccess {
            base,
            owner_class,
            field_idx,
            ..
        } = &e.kind
        {
            if base.ty == CppType::Class("std::string".to_owned()) && self.this_const {
                let _ = (owner_class, field_idx);
            }
            // field-level const
            if let Some(ci) = self.s.classes.get(owner_class) {
                if let Some(f) = ci.fields.iter().find(|f| f.field_idx == *field_idx) {
                    if f.is_const {
                        self.err(
                            "E-CPP-CONST-WRITE",
                            span,
                            format!("cannot assign to const member '{}'", f.name),
                            "remove `const` from the member declaration",
                        );
                        return false;
                    }
                }
            }
            // const receiver
            if self.this_const && matches!(base.kind, CheckedExprKind::This) {
                self.err(
                    "E-CPP-CONST-WRITE",
                    span,
                    "cannot modify member through `const this`",
                    "drop the `const` qualifier from the member function",
                );
                return false;
            }
        }
        true
    }

    pub(crate) fn binary(&mut self, op: BinOp, lhs: &Expr, rhs: &Expr, span: &Span) -> CheckedExpr {
        // Stream insertion: cout << x, oss << x
        if op == BinOp::Shl {
            let l = self.expr(lhs);
            let l_is_ostream = matches!(&l.kind, CheckedExprKind::OStreamRef { .. })
                || matches!(&l.ty, CppType::Class(cn) if cn == "std::ostream");
            if l_is_ostream {
                let is_err = match &l.kind {
                    CheckedExprKind::OStreamRef { is_err } => *is_err,
                    _ => false,
                };
                let r = self.expr(rhs);
                return CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::StreamWrite { is_err },
                        args: vec![l, r],
                    },
                    ty: CppType::Class("std::ostream".to_owned()),
                    cat: ValueCat::LValue,
                    span: span.clone(),
                };
            }
            let is_oss_chain = matches!(&l.ty, CppType::Class(cn) if cn == "std::ostringstream")
                || matches!(&l.ty, CppType::Pointer { pointee, .. } if matches!(**pointee, CppType::Class(ref cn) if cn == "std::ostringstream"));
            if is_oss_chain {
                let r = self.expr(rhs);
                return CheckedExpr {
                    kind: CheckedExprKind::StlOp {
                        op: StlCallOp::OStringStreamWrite,
                        args: vec![l, r],
                    },
                    // Chain marker: an oss* so further `<<` inserts (and value
                    // contexts) see a plain pointer value.
                    ty: CppType::Pointer {
                        pointee: Box::new(CppType::Class("std::ostringstream".to_owned())),
                        is_const: false,
                    },
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
            // Fall through to normal shift handling with l already checked
            let r = self.expr(rhs);
            return self.binary_numeric(op, l, r, span);
        }
        let l = self.expr(lhs);
        let r = self.expr(rhs);
        // Logical operators
        if op == BinOp::LogAnd || op == BinOp::LogOr {
            let lb = self.to_bool(l, &lhs.span);
            let rb = self.to_bool(r, &rhs.span);
            return CheckedExpr {
                kind: CheckedExprKind::Binary {
                    op,
                    lhs: Box::new(lb),
                    rhs: Box::new(rb),
                },
                ty: CppType::Bool,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        // Class operator overloading
        if matches!(l.ty, CppType::Class(_)) || matches!(r.ty, CppType::Class(_)) {
            if let Some(c) = self.try_operator_binary(op, l.clone(), r.clone(), span) {
                return c;
            }
        }
        self.binary_numeric(op, l, r, span)
    }
}

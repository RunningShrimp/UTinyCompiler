use super::*;

// ============================================================================
// Expression entry
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn expr(&mut self, e: &Expr) -> CheckedExpr {
        match &e.kind {
            ExprKind::IntLit { value, suffix } => {
                let v = *value;
                let (ty, signed) = match suffix {
                    IntSuffix::None => {
                        if v <= i32::MAX as u128 {
                            (CppType::Int, true)
                        } else {
                            (CppType::Long, true)
                        }
                    }
                    IntSuffix::U => (CppType::UInt, false),
                    IntSuffix::L => (CppType::Long, true),
                    IntSuffix::UL => (CppType::ULong, false),
                    IntSuffix::LL => (CppType::LongLong, true),
                    IntSuffix::ULL => (CppType::ULongLong, false),
                };
                let kind = if signed || v <= i64::MAX as u128 {
                    CheckedExprKind::IntLit(v as i64)
                } else {
                    CheckedExprKind::UIntLit(v as u64)
                };
                CheckedExpr {
                    kind,
                    ty,
                    cat: ValueCat::PRValue,
                    span: e.span.clone(),
                }
            }
            ExprKind::FloatLit { value, is_f32 } => CheckedExpr {
                kind: CheckedExprKind::FloatLit(*value),
                ty: if *is_f32 {
                    CppType::Float
                } else {
                    CppType::Double
                },
                cat: ValueCat::PRValue,
                span: e.span.clone(),
            },
            ExprKind::BoolLit(b) => CheckedExpr {
                kind: CheckedExprKind::BoolLit(*b),
                ty: CppType::Bool,
                cat: ValueCat::PRValue,
                span: e.span.clone(),
            },
            ExprKind::CharLit(c) => CheckedExpr {
                kind: CheckedExprKind::CharLit(*c),
                ty: CppType::Char,
                cat: ValueCat::PRValue,
                span: e.span.clone(),
            },
            ExprKind::StrLit(bytes) => CheckedExpr {
                kind: CheckedExprKind::StrLit(bytes.clone()),
                ty: CppType::Class("std::string".to_owned()),
                cat: ValueCat::PRValue,
                span: e.span.clone(),
            },
            ExprKind::Nullptr => CheckedExpr {
                kind: CheckedExprKind::Nullptr,
                ty: CppType::NullptrT,
                cat: ValueCat::PRValue,
                span: e.span.clone(),
            },
            ExprKind::This => {
                let Some(cc) = &self.this_class else {
                    self.err(
                        "E-CPP-BIND",
                        &e.span,
                        "`this` used outside of a non-static member function",
                        "use `this` only inside class member functions",
                    );
                    return self.error_expr(&e.span);
                };
                CheckedExpr {
                    kind: CheckedExprKind::This,
                    ty: CppType::Class(cc.clone()),
                    cat: ValueCat::PRValue,
                    span: e.span.clone(),
                }
            }
            ExprKind::Ident(qn) => self.ident(qn, &e.span),
            ExprKind::Unary { op, expr } => self.unary(*op, expr, &e.span),
            ExprKind::PostIncDec { is_inc, expr } => self.post_incdec(*is_inc, expr, &e.span),
            ExprKind::Binary { op, lhs, rhs } => self.binary(*op, lhs, rhs, &e.span),
            ExprKind::Assign { op, lhs, rhs } => self.assign(*op, lhs, rhs, &e.span),
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let c = self.expr(cond);
                let c = self.to_bool(c, &cond.span);
                let t = self.expr(then_expr);
                let el = self.expr(else_expr);
                let rt = common_type(&t.ty, &el.ty);
                let t = self.convert(t, &rt, &then_expr.span);
                let el = self.convert(el, &rt, &else_expr.span);
                CheckedExpr {
                    kind: CheckedExprKind::Ternary {
                        cond: Box::new(c),
                        then_expr: Box::new(t),
                        else_expr: Box::new(el),
                    },
                    ty: rt,
                    cat: ValueCat::PRValue,
                    span: e.span.clone(),
                }
            }
            ExprKind::Call { callee, args } => self.call(callee, args, &e.span),
            ExprKind::Member {
                base,
                is_arrow,
                name,
                template_args: _,
                member_span,
            } => self.member(base, *is_arrow, name, member_span, &e.span, false),
            ExprKind::Index { base, index } => self.index(base, index, &e.span),
            ExprKind::Cast { kind, target, expr } => self.cast(kind, target, expr, &e.span),
            ExprKind::Construct {
                ty,
                args,
                is_brace: _,
            } => {
                let target = self.s.resolve_type(ty);
                let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
                self.construct_value(&target, checked, &e.span)
            }
            ExprKind::InitList(elems) => {
                let checked: Vec<CheckedExpr> = elems.iter().map(|x| self.expr(x)).collect();
                CheckedExpr {
                    kind: CheckedExprKind::InitList(checked),
                    ty: CppType::InitList(Box::new(CppType::Error)),
                    cat: ValueCat::PRValue,
                    span: e.span.clone(),
                }
            }
            ExprKind::New {
                ty,
                args,
                is_array,
                array_len,
            } => self.new_expr(ty, args, *is_array, array_len.as_deref(), &e.span),
            ExprKind::Delete { expr, is_array } => {
                let target = self.expr(expr);
                let elem = match &target.ty {
                    CppType::Pointer { pointee, .. } => (**pointee).clone(),
                    _ => CppType::Error,
                };
                let dtor = self.s.dtor_for_type(&elem);
                CheckedExpr {
                    kind: CheckedExprKind::DeleteObj {
                        expr: Box::new(target),
                        elem_ty: elem,
                        dtor_mangled: dtor,
                        is_virtual_dtor: false,
                        is_array: *is_array,
                    },
                    ty: CppType::Void,
                    cat: ValueCat::PRValue,
                    span: e.span.clone(),
                }
            }
            ExprKind::SizeofType(te) => {
                let t = self.s.resolve_type(te);
                let sz = self.s.approx_sizeof(&t);
                CheckedExpr {
                    kind: CheckedExprKind::IntLit(sz as i64),
                    ty: CppType::ULong,
                    cat: ValueCat::PRValue,
                    span: e.span.clone(),
                }
            }
            ExprKind::SizeofExpr(inner) => {
                let ce = self.expr(inner);
                let sz = self.s.approx_sizeof(&ce.ty);
                CheckedExpr {
                    kind: CheckedExprKind::IntLit(sz as i64),
                    ty: CppType::ULong,
                    cat: ValueCat::PRValue,
                    span: e.span.clone(),
                }
            }
            ExprKind::Lambda {
                capture_default,
                captures,
                params,
                ret_type,
                body,
            } => self.lambda(
                capture_default,
                captures,
                params,
                ret_type.as_ref(),
                body,
                &e.span,
            ),
            ExprKind::ThrowExpr(inner) => {
                let _ = inner;
                self.err(
                    "E-CPP-SYNTAX",
                    &e.span,
                    "`throw` is only supported as a statement",
                    "use a `throw expr;` statement",
                );
                self.error_expr(&e.span)
            }
        }
    }

    #[allow(clippy::wrong_self_convention)]
    pub(crate) fn to_bool(&mut self, e: CheckedExpr, span: &Span) -> CheckedExpr {
        if e.ty == CppType::Bool || e.ty == CppType::Error {
            return e;
        }
        // Class types with operator bool (unique_ptr/shared_ptr/optional)
        if let CppType::Class(cn) = &e.ty {
            let stl = self.s.classes.get(cn).and_then(|c| c.stl_kind.clone());
            let op = match stl {
                Some(StlKind::UniquePtr(inner)) => Some(StlCallOp::UniqueBool(inner)),
                Some(StlKind::SharedPtr(inner)) => Some(StlCallOp::SharedBool(inner)),
                Some(StlKind::Optional(inner)) => Some(StlCallOp::OptHasValue(inner)),
                _ => None,
            };
            if let Some(op) = op {
                return CheckedExpr {
                    kind: CheckedExprKind::StlOp { op, args: vec![e] },
                    ty: CppType::Bool,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                };
            }
        }
        if e.ty.is_arithmetic()
            || matches!(
                e.ty,
                CppType::Pointer { .. } | CppType::NullptrT | CppType::Enum(_)
            )
        {
            return CheckedExpr {
                kind: CheckedExprKind::Cast {
                    expr: Box::new(e),
                    from: CppType::Error,
                    to: CppType::Bool,
                },
                ty: CppType::Bool,
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        self.err(
            "E-CPP-BIND",
            span,
            format!(
                "expression of type '{}' is not convertible to bool",
                e.ty.display()
            ),
            "use a comparison or an arithmetic/pointer expression as the condition",
        );
        e
    }
}

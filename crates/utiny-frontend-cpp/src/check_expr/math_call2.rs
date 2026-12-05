use super::*;

// ============================================================================
// std:: free function recognition (move, swap, make_*, algorithms, string utils)
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn math_call2(
        &mut self,
        op: &str,
        a: CheckedExpr,
        b: CheckedExpr,
        span: &Span,
    ) -> CheckedExpr {
        let sym = match op {
            "pow" => "__utiny_cpp_pow",
            "fmod" => "__utiny_cpp_fmod",
            "atan2" => "__utiny_cpp_atan2",
            _ => "__utiny_cpp_pow",
        };
        CheckedExpr {
            kind: CheckedExprKind::CallDirect {
                mangled: sym.to_owned(),
                args: vec![a, b],
            },
            ty: CppType::Double,
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }
}

pub(super) fn iter_elem_ty(ty: &CppType) -> Option<CppType> {
    match ty {
        CppType::Class(cn) => {
            // __iter_TAG synthesized iterator type; elem stored via name is unavailable,
            // so iterators carry their elem type in the alias info instead.
            let _ = cn.starts_with("__iter_");
            None
        }
        _ => None,
    }
}

pub(super) fn pair_name(a: &CppType, b: &CppType) -> String {
    format!("std::pair<{}, {}>", a.display(), b.display())
}

// ============================================================================
// Unary / binary / assignment operators
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn unary(&mut self, op: UnaryOp, inner: &Expr, span: &Span) -> CheckedExpr {
        match op {
            UnaryOp::Deref => {
                // `*this` yields the object itself as an lvalue
                if matches!(inner.kind, ExprKind::This) {
                    let e = self.expr(inner);
                    let ty = e.ty.clone();
                    return CheckedExpr {
                        kind: CheckedExprKind::Unary {
                            op,
                            expr: Box::new(e),
                        },
                        ty,
                        cat: ValueCat::LValue,
                        span: span.clone(),
                    };
                }
                let e = self.expr(inner);
                let e_ty = e.ty.clone();
                match &e_ty {
                    CppType::Pointer { pointee, .. } => {
                        let known_null = match &e.kind {
                            CheckedExprKind::Nullptr => true,
                            CheckedExprKind::Var(n) => self.lookup(n).is_some_and(|v| v.known_null),
                            _ => false,
                        };
                        if known_null {
                            self.err(
                                "E-CPP-NULL-DEREF",
                                span,
                                "dereferencing a pointer that is statically known to be nullptr",
                                "initialize the pointer before dereferencing it",
                            );
                        }
                        CheckedExpr {
                            kind: CheckedExprKind::Unary {
                                op,
                                expr: Box::new(e),
                            },
                            ty: (**pointee).clone(),
                            cat: ValueCat::LValue,
                            span: span.clone(),
                        }
                    }
                    CppType::Class(cn) => {
                        // STL: *optional, *unique_ptr, *shared_ptr, *iterator
                        let stl = self.s.classes.get(cn).and_then(|c| c.stl_kind.clone());
                        match stl {
                            Some(StlKind::Optional(t)) => CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::OptValue(t.clone()),
                                    args: vec![e],
                                },
                                ty: t,
                                cat: ValueCat::LValue,
                                span: span.clone(),
                            },
                            Some(StlKind::UniquePtr(t)) => CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::UniqueDeref(t.clone()),
                                    args: vec![e],
                                },
                                ty: t,
                                cat: ValueCat::LValue,
                                span: span.clone(),
                            },
                            Some(StlKind::SharedPtr(t)) => CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::SharedDeref(t.clone()),
                                    args: vec![e],
                                },
                                ty: t,
                                cat: ValueCat::LValue,
                                span: span.clone(),
                            },
                            Some(StlKind::VectorIter(t)) | Some(StlKind::ArrayIter(t, _)) => {
                                CheckedExpr {
                                    kind: CheckedExprKind::StlOp {
                                        op: StlCallOp::IterDeref(t.clone()),
                                        args: vec![e],
                                    },
                                    ty: t,
                                    cat: ValueCat::LValue,
                                    span: span.clone(),
                                }
                            }
                            Some(StlKind::MapIter(k, v)) => {
                                let pair = CppType::Class(pair_name(&k, &v));
                                CheckedExpr {
                                    kind: CheckedExprKind::StlOp {
                                        op: StlCallOp::IterDeref(pair.clone()),
                                        args: vec![e],
                                    },
                                    ty: pair,
                                    cat: ValueCat::LValue,
                                    span: span.clone(),
                                }
                            }
                            Some(StlKind::BackInsertIter(t)) => CheckedExpr {
                                kind: CheckedExprKind::StlOp {
                                    op: StlCallOp::IterDeref(t),
                                    args: vec![e],
                                },
                                ty: CppType::Class(cn.clone()),
                                cat: ValueCat::LValue,
                                span: span.clone(),
                            },
                            _ => {
                                // overloaded operator*
                                if let Some(call) =
                                    self.try_operator_method(e, OpKindRef::Deref, vec![], span)
                                {
                                    return call;
                                }
                                self.err(
                                    "E-CPP-BIND",
                                    span,
                                    format!("cannot dereference expression of type '{}'", cn),
                                    "only pointers, iterators, optional, and smart pointers support `*`",
                                );
                                self.error_expr(span)
                            }
                        }
                    }
                    _ => {
                        self.err(
                            "E-CPP-BIND",
                            span,
                            format!("cannot dereference expression of type '{}'", e.ty.display()),
                            "unary `*` requires a pointer operand",
                        );
                        self.error_expr(span)
                    }
                }
            }
            UnaryOp::AddrOf => {
                let e = self.expr(inner);
                if e.cat == ValueCat::PRValue && !matches!(e.ty, CppType::Class(_)) {
                    // &rvalue only allowed for class temporaries
                }
                let pt = CppType::Pointer {
                    pointee: Box::new(e.ty.strip_ref().clone()),
                    is_const: false,
                };
                CheckedExpr {
                    kind: CheckedExprKind::Unary {
                        op,
                        expr: Box::new(e),
                    },
                    ty: pt,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                }
            }
            UnaryOp::PreInc | UnaryOp::PreDec => {
                let e = self.expr(inner);
                let e_ty_c = e.ty.clone();
                if let CppType::Class(cn) = &e_ty_c {
                    if self
                        .s
                        .classes
                        .get(cn)
                        .and_then(|c| c.stl_kind.clone())
                        .is_some()
                    {
                        let elem = iter_elem_of_class(self.s, cn);
                        let op = if op == UnaryOp::PreInc {
                            StlCallOp::IterInc(elem.unwrap_or(CppType::Error))
                        } else {
                            StlCallOp::IterDec(elem.unwrap_or(CppType::Error))
                        };
                        let ty = e.ty.clone();
                        return CheckedExpr {
                            kind: CheckedExprKind::StlOp { op, args: vec![e] },
                            ty,
                            cat: ValueCat::LValue,
                            span: span.clone(),
                        };
                    }
                    if let Some(c) = self.try_operator_method(
                        e.clone(),
                        if op == UnaryOp::PreInc {
                            OpKindRef::Inc
                        } else {
                            OpKindRef::Dec
                        },
                        vec![],
                        span,
                    ) {
                        return c;
                    }
                }
                if !self.check_lvalue_write(&e, span) {
                    return self.error_expr(span);
                }
                let rt = e.ty.strip_ref().clone();
                CheckedExpr {
                    kind: CheckedExprKind::Unary {
                        op,
                        expr: Box::new(e),
                    },
                    ty: rt,
                    cat: ValueCat::LValue,
                    span: span.clone(),
                }
            }
            UnaryOp::Neg | UnaryOp::Pos | UnaryOp::BitNot | UnaryOp::LogNot => {
                let e = self.expr(inner);
                if op == UnaryOp::LogNot {
                    let b = self.to_bool(e, span);
                    return CheckedExpr {
                        kind: CheckedExprKind::Unary {
                            op,
                            expr: Box::new(b),
                        },
                        ty: CppType::Bool,
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    };
                }
                let rt = e.ty.clone();
                CheckedExpr {
                    kind: CheckedExprKind::Unary {
                        op,
                        expr: Box::new(e),
                    },
                    ty: rt,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                }
            }
        }
    }
}

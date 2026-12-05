use super::*;

// ============================================================================
// Calls, overload resolution, member access, indexing, casts
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn convert_recv_to_base(
        &mut self,
        recv: CheckedExpr,
        owner: &str,
        span: &Span,
    ) -> CheckedExpr {
        let recv_base = recv.ty.strip_ref().clone();
        let recv_cls: Option<&str> = match &recv_base {
            CppType::Class(rc) => Some(rc.as_str()),
            CppType::Pointer { pointee, .. } => match &**pointee {
                CppType::Class(rc) => Some(rc.as_str()),
                _ => None,
            },
            _ => None,
        };
        if let Some(rc) = recv_cls {
            if rc != owner {
                if let Some(path) = self.s.find_base_path(rc, owner) {
                    let is_ptr = matches!(recv_base, CppType::Pointer { .. });
                    return CheckedExpr {
                        kind: CheckedExprKind::DerivedToBasePtr {
                            expr: Box::new(recv),
                            base_path: path,
                            target_ptr_ty: CppType::Class(owner.to_owned()),
                        },
                        ty: if is_ptr {
                            CppType::Pointer {
                                pointee: Box::new(CppType::Class(owner.to_owned())),
                                is_const: self.this_const,
                            }
                        } else {
                            CppType::Class(owner.to_owned())
                        },
                        cat: if is_ptr {
                            ValueCat::PRValue
                        } else {
                            ValueCat::LValue
                        },
                        span: span.clone(),
                    };
                }
            }
        }
        recv
    }

    pub(crate) fn index(&mut self, base: &Expr, index: &Expr, span: &Span) -> CheckedExpr {
        let b = self.expr(base);
        let i = self.expr(index);
        match b.ty.strip_ref().clone() {
            CppType::Array { elem, len } => {
                // Constant bounds check
                if let CheckedExprKind::IntLit(v) = i.kind {
                    if v < 0 || v as u64 >= len {
                        self.err(
                            "E-CPP-ARRAY-BOUNDS",
                            span,
                            format!("array index {v} is out of bounds for array of size {len}"),
                            "keep the index within [0, N - 1]",
                        );
                    }
                }
                CheckedExpr {
                    kind: CheckedExprKind::ArrayIndex {
                        base: Box::new(b),
                        index: Box::new(i),
                    },
                    ty: (*elem).clone(),
                    cat: ValueCat::LValue,
                    span: span.clone(),
                }
            }
            CppType::Pointer { pointee, .. } => CheckedExpr {
                kind: CheckedExprKind::ArrayIndex {
                    base: Box::new(b),
                    index: Box::new(i),
                },
                ty: (*pointee).clone(),
                cat: ValueCat::LValue,
                span: span.clone(),
            },
            CppType::Class(cn) => {
                let stl = self.s.classes.get(&cn).and_then(|c| c.stl_kind.clone());
                match stl {
                    Some(StlKind::Vector(elem)) => CheckedExpr {
                        kind: CheckedExprKind::StlOp {
                            op: StlCallOp::VecIndex(elem.clone()),
                            args: vec![b, i],
                        },
                        ty: elem,
                        cat: ValueCat::LValue,
                        span: span.clone(),
                    },
                    Some(StlKind::Array(elem, len)) => CheckedExpr {
                        kind: CheckedExprKind::StlOp {
                            op: StlCallOp::ArrIndex(elem.clone(), len),
                            args: vec![b, i],
                        },
                        ty: elem,
                        cat: ValueCat::LValue,
                        span: span.clone(),
                    },
                    Some(StlKind::Map(k, v)) | Some(StlKind::UnorderedMap(k, v)) => {
                        let kc = self.convert(i, &k, span);
                        CheckedExpr {
                            kind: CheckedExprKind::StlOp {
                                op: StlCallOp::MapIndexGetOrInsert(k.clone(), v.clone()),
                                args: vec![b, kc],
                            },
                            ty: v,
                            cat: ValueCat::LValue,
                            span: span.clone(),
                        }
                    }
                    Some(StlKind::String) | Some(StlKind::StringView) => CheckedExpr {
                        kind: CheckedExprKind::StlOp {
                            op: StlCallOp::StrIndex,
                            args: vec![b, i],
                        },
                        ty: CppType::Char,
                        cat: ValueCat::LValue,
                        span: span.clone(),
                    },
                    _ => {
                        // operator[]
                        if let Some(c) = self.try_operator_subscript(b, vec![i], span) {
                            return c;
                        }
                        self.err(
                            "E-CPP-BIND",
                            span,
                            format!("type '{cn}' does not support subscripting"),
                            "provide operator[] or use an array/vector/map/string",
                        );
                        self.error_expr(span)
                    }
                }
            }
            t => {
                self.err(
                    "E-CPP-BIND",
                    span,
                    format!("type '{}' does not support subscripting", t.display()),
                    "subscript requires an array, pointer, vector, map, or string",
                );
                self.error_expr(span)
            }
        }
    }

    pub(crate) fn cast(
        &mut self,
        kind: &CastKind,
        target: &super::super::ast::TypeExpr,
        expr: &Expr,
        span: &Span,
    ) -> CheckedExpr {
        let to = self.s.resolve_type(target);
        let e = self.expr(expr);
        let from = e.ty.clone();
        match kind {
            CastKind::Const => {
                // const_cast: only adjusts cv-qualifiers
                CheckedExpr {
                    kind: CheckedExprKind::Cast {
                        expr: Box::new(e),
                        from,
                        to: to.clone(),
                    },
                    ty: to,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                }
            }
            CastKind::Reinterpret => {
                if matches!(to, CppType::Pointer { .. }) || matches!(from, CppType::Pointer { .. })
                {
                    CheckedExpr {
                        kind: CheckedExprKind::Cast {
                            expr: Box::new(e),
                            from,
                            to: to.clone(),
                        },
                        ty: to,
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    }
                } else {
                    self.s.emit_unsupported(
                        span.clone(),
                        "reinterpret_cast_non_pointer",
                        "reinterpret_cast between non-pointer types is outside deterministic VM scope",
                    );
                    self.error_expr(span)
                }
            }
            CastKind::Dynamic => {
                self.s.emit_unsupported(
                    span.clone(),
                    "dynamic_cast",
                    "dynamic_cast (RTTI) is outside deterministic VM scope; use static polymorphism or checked downcasts",
                );
                self.error_expr(span)
            }
            _ => {
                // static_cast / C-style / functional
                // Any type can be cast to void (discarded, e.g. `(void)expr;`).
                if matches!(to, CppType::Void) {
                    return CheckedExpr {
                        kind: CheckedExprKind::Cast {
                            expr: Box::new(e),
                            from,
                            to: to.clone(),
                        },
                        ty: to,
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    };
                }
                let valid = from.is_arithmetic() && to.is_arithmetic()
                    || matches!(from, CppType::Enum(_)) && to.is_int()
                    || from.is_int() && matches!(to, CppType::Enum(_))
                    || matches!(from, CppType::Pointer { .. })
                        && matches!(to, CppType::Pointer { .. } | CppType::Bool)
                    || matches!(from, CppType::NullptrT) && matches!(to, CppType::Pointer { .. })
                    || from.is_int() && matches!(to, CppType::Pointer { .. })
                    || matches!(from, CppType::Pointer { .. }) && to.is_int()
                    || from == to;
                if !valid {
                    // derived->base or base->derived pointers
                    let fb = from.strip_ref();
                    let tb = to.strip_ref();
                    if let (CppType::Class(fc), CppType::Class(tc)) = (fb, tb) {
                        if self.s.is_derived_from(fc, tc) || self.s.is_derived_from(tc, fc) {
                            return CheckedExpr {
                                kind: CheckedExprKind::Cast {
                                    expr: Box::new(e),
                                    from,
                                    to: to.clone(),
                                },
                                ty: to,
                                cat: ValueCat::PRValue,
                                span: span.clone(),
                            };
                        }
                    }
                    self.err(
                        "E-CPP-BIND",
                        span,
                        format!(
                            "invalid static_cast from '{}' to '{}'",
                            from.display(),
                            to.display()
                        ),
                        "check that the conversion is valid",
                    );
                    return self.error_expr(span);
                }
                CheckedExpr {
                    kind: CheckedExprKind::Cast {
                        expr: Box::new(e),
                        from,
                        to: to.clone(),
                    },
                    ty: to,
                    cat: ValueCat::PRValue,
                    span: span.clone(),
                }
            }
        }
    }
}

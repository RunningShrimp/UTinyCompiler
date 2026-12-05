use super::*;

// ============================================================================
// Conversions & construction
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn convert(&mut self, e: CheckedExpr, to: &CppType, span: &Span) -> CheckedExpr {
        let from = e.ty.clone();
        // unique_ptr copy is always a hard error, even when types match exactly
        if let (CppType::Class(fc), CppType::Class(tc)) = (&from, to) {
            if fc == tc {
                if let Some(StlKind::UniquePtr(inner)) =
                    self.s.classes.get(fc).and_then(|c| c.stl_kind.clone())
                {
                    // Only lvalue copies are ill-formed; prvalue/xvalue results
                    // (e.g. from std::make_unique) move/elide.
                    if e.cat == ValueCat::LValue {
                        self.err(
                            "E-CPP-DELETED-FN",
                            span,
                            format!("cannot copy std::unique_ptr<{}>", inner.display()),
                            "use `std::move(...)` to transfer unique ownership",
                        );
                        return e;
                    }
                    // Move: steal the pointer
                    return CheckedExpr {
                        kind: CheckedExprKind::StlOp {
                            op: StlCallOp::UniqueGet(inner),
                            args: vec![e],
                        },
                        ty: to.clone(),
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    };
                }
            }
        }
        // Same-class copy/move construction: resolve the best ctor (copy for
        // lvalues, move for rvalues) whenever the class declares constructors.
        if from == *to {
            if let (CppType::Class(fc), CppType::Class(_)) = (&from, to) {
                let cn = fc.clone();
                // shared_ptr copies from an lvalue bump the strong refcount;
                // prvalue/xvalue results (e.g. make_shared) move, not clone.
                if e.cat == ValueCat::LValue {
                    if let Some(StlKind::SharedPtr(inner)) =
                        self.s.classes.get(&cn).and_then(|c| c.stl_kind.clone())
                    {
                        return CheckedExpr {
                            kind: CheckedExprKind::StlOp {
                                op: StlCallOp::SharedClone(inner),
                                args: vec![e],
                            },
                            ty: to.clone(),
                            cat: ValueCat::PRValue,
                            span: span.clone(),
                        };
                    }
                }
                let has_ctors = self
                    .s
                    .classes
                    .get(&cn)
                    .is_some_and(|ci| ci.methods.iter().any(|m| m.is_ctor));
                if has_ctors {
                    let mut args = vec![e];
                    if let Some(ctor) = self.resolve_ctor(&cn, &mut args, span) {
                        return CheckedExpr {
                            kind: CheckedExprKind::Construct {
                                class_name: cn.clone(),
                                ctor_mangled: Some(ctor),
                                args,
                                is_aggregate: false,
                            },
                            ty: to.clone(),
                            cat: ValueCat::PRValue,
                            span: span.clone(),
                        };
                    }
                    return args
                        .into_iter()
                        .next()
                        .unwrap_or_else(|| self.error_expr(span));
                }
            }
            return e;
        }
        if from == CppType::Error || *to == CppType::Error {
            return e;
        }
        // Reference target: bind directly
        if to.is_ref() {
            let inner = to.strip_ref();
            if from.strip_ref() == inner {
                return e;
            }
            // Derived -> base reference
            if let (CppType::Class(fc), CppType::Class(tc)) = (from.strip_ref(), inner) {
                if fc != tc {
                    if let Some(path) = self.s.find_base_path(fc, tc) {
                        let cat = e.cat;
                        return CheckedExpr {
                            kind: CheckedExprKind::DerivedToBasePtr {
                                expr: Box::new(e),
                                base_path: path,
                                target_ptr_ty: (*inner).clone(),
                            },
                            ty: to.clone(),
                            cat,
                            span: span.clone(),
                        };
                    }
                }
            }
            // const ref binds converted temporaries (e.g. const char* -> std::string)
            if let CppType::LValueRef { is_const: true, .. } = to {
                let conv = self.convert(e, inner, span);
                return conv;
            }
            return e;
        }
        // Nullptr -> pointer
        if matches!(from, CppType::NullptrT) && matches!(to, CppType::Pointer { .. }) {
            return CheckedExpr {
                kind: CheckedExprKind::Cast {
                    expr: Box::new(e),
                    from,
                    to: to.clone(),
                },
                ty: to.clone(),
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        // unique_ptr<Derived> -> unique_ptr<Base> and shared_ptr<Derived> -> shared_ptr<Base>
        let from_b = from.strip_ref().clone();
        if let (CppType::Class(fc), CppType::Class(tc)) = (&from_b, to) {
            if fc != tc {
                let from_stl = self.s.classes.get(fc).and_then(|c| c.stl_kind.clone());
                let to_stl = self.s.classes.get(tc).and_then(|c| c.stl_kind.clone());
                if let (Some(from_k), Some(to_k)) = (from_stl, to_stl) {
                    match (&from_k, &to_k) {
                        (StlKind::UniquePtr(fe), StlKind::UniquePtr(te))
                        | (StlKind::SharedPtr(fe), StlKind::SharedPtr(te)) => {
                            let fcn = match fe {
                                CppType::Class(n) => n.clone(),
                                _ => return e,
                            };
                            let tcn = match te {
                                CppType::Class(n) => n.clone(),
                                _ => return e,
                            };
                            if self.s.is_derived_from(&fcn, &tcn) {
                                let path = self.s.find_base_path(&fcn, &tcn).unwrap_or_default();
                                let op = if matches!(from_k, StlKind::UniquePtr(_)) {
                                    StlCallOp::UniqueUpcast {
                                        from_elem: fe.clone(),
                                        to_elem: te.clone(),
                                        base_field_path: path,
                                    }
                                } else {
                                    StlCallOp::SharedUpcast {
                                        from_elem: fe.clone(),
                                        to_elem: te.clone(),
                                        base_field_path: path,
                                    }
                                };
                                return CheckedExpr {
                                    kind: CheckedExprKind::StlOp { op, args: vec![e] },
                                    ty: to.clone(),
                                    cat: ValueCat::PRValue,
                                    span: span.clone(),
                                };
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        // Same class: copy/move construction (strip source references)
        if let (CppType::Class(fc), CppType::Class(tc)) = (&from_b, to) {
            if fc == tc {
                if let CppType::Class(cn) = to {
                    let stl = self.s.classes.get(cn).and_then(|c| c.stl_kind.clone());
                    let _ = stl;
                    // Class copy: if source is xvalue/prvalue and no user copy ctor -> bitcopy OK
                    if e.cat == ValueCat::PRValue && !self.class_has_user_copy_ctor(cn) {
                        return e;
                    }
                    if e.cat == ValueCat::XValue && !self.class_has_user_copy_ctor(cn) {
                        return e;
                    }
                    // Otherwise invoke copy ctor
                    let mut args = vec![e];
                    if let Some(ctor) = self.resolve_ctor(cn, &mut args, span) {
                        return CheckedExpr {
                            kind: CheckedExprKind::Construct {
                                class_name: cn.clone(),
                                ctor_mangled: Some(ctor),
                                args,
                                is_aggregate: false,
                            },
                            ty: to.clone(),
                            cat: ValueCat::PRValue,
                            span: span.clone(),
                        };
                    }
                    return args
                        .into_iter()
                        .next()
                        .unwrap_or_else(|| self.error_expr(span));
                }
            }
            // Derived class -> base class value (pointer/ref slicing not allowed; pointers only)
        }
        // Derived ptr -> base ptr (compare pointee classes)
        if let (CppType::Pointer { pointee: fp, .. }, CppType::Pointer { pointee: tp, .. }) =
            (&from, to)
        {
            if let (CppType::Class(fc), CppType::Class(tc)) = ((**fp).clone(), (**tp).clone()) {
                if fc != tc {
                    if let Some(path) = self.s.find_base_path(&fc, &tc) {
                        return CheckedExpr {
                            kind: CheckedExprKind::DerivedToBasePtr {
                                expr: Box::new(e),
                                base_path: path,
                                target_ptr_ty: to.clone(),
                            },
                            ty: to.clone(),
                            cat: ValueCat::PRValue,
                            span: span.clone(),
                        };
                    }
                }
            }
            return e;
        }
        // std::optional<T> from T or nullopt
        if let CppType::Class(cn) = to {
            if let Some(StlKind::Optional(inner)) =
                self.s.classes.get(cn).and_then(|c| c.stl_kind.clone())
            {
                if matches!(&from, CppType::Class(rc) if rc == "std::nullopt_t") {
                    return CheckedExpr {
                        kind: CheckedExprKind::StlOp {
                            op: StlCallOp::OptNone(inner),
                            args: vec![],
                        },
                        ty: to.clone(),
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    };
                }
                if from.strip_ref() != &inner {
                    let _ = inner;
                } else {
                    let conv = self.convert(e, &inner, span);
                    return CheckedExpr {
                        kind: CheckedExprKind::StlOp {
                            op: StlCallOp::OptSome(inner.clone()),
                            args: vec![conv],
                        },
                        ty: to.clone(),
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    };
                }
            }
        }
        // std::string -> const char*
        let from_is_str = matches!(&from_b, CppType::Class(cn) if cn == "std::string" || cn == "std::string_view");
        let to_is_cstr =
            matches!(to, CppType::Pointer { pointee, .. } if matches!(**pointee, CppType::Char));
        if from_is_str && to_is_cstr {
            return CheckedExpr {
                kind: CheckedExprKind::StlOp {
                    op: StlCallOp::StrCStr,
                    args: vec![e],
                },
                ty: to.clone(),
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        // const char* -> std::string
        let to_is_string =
            matches!(to, CppType::Class(cn) if cn == "std::string" || cn == "std::string_view");
        if to_is_string {
            let from_is_str = matches!(&from_b, CppType::Class(cn) if cn == "std::string" || cn == "std::string_view");
            if from_is_str {
                return e;
            }
            return self.to_string_type(e, span);
        }
        // Numeric/enum conversions
        if (from.is_arithmetic() && to.is_arithmetic())
            || (matches!(from, CppType::Enum(_)) && to.is_int())
            || (from.is_int() && matches!(to, CppType::Enum(_)))
            || (matches!(from, CppType::Pointer { .. }) && *to == CppType::Bool)
        {
            // Implicit narrowing warning (explicit static_cast is exempt)
            let narrowing = (from.is_float() && to.is_int())
                || (from.is_int()
                    && to.is_int()
                    && from.bit_width() > to.bit_width()
                    && *to != CppType::Bool);
            if narrowing
                && !matches!(
                    e.kind,
                    CheckedExprKind::Cast { .. }
                        | CheckedExprKind::IntLit(_)
                        | CheckedExprKind::UIntLit(_)
                )
            {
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
            return CheckedExpr {
                kind: CheckedExprKind::Cast {
                    expr: Box::new(e),
                    from,
                    to: to.clone(),
                },
                ty: to.clone(),
                cat: ValueCat::PRValue,
                span: span.clone(),
            };
        }
        e
    }
}

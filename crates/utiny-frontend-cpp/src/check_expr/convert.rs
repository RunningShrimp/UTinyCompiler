use super::*;

mod pointer;
mod scalar;

/// What one conversion family did: either it produced the converted
/// expression, or the expression passed through and the caller keeps trying
/// the remaining families.
enum Converted {
    Done(CheckedExpr),
    Pass(CheckedExpr),
}

impl From<CheckedExpr> for Converted {
    fn from(expr: CheckedExpr) -> Self {
        Converted::Done(expr)
    }
}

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
        let e = match self.convert_reference(e, &from, to, span) {
            Converted::Done(done) => return done,
            Converted::Pass(e) => e,
        };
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
        let from_b = from.strip_ref().clone();
        let e = match self.convert_smart_pointer_upcast(e, &from_b, to, span) {
            Converted::Done(done) => return done,
            Converted::Pass(e) => e,
        };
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
        let e = match self.convert_derived_ptr(e, &from, to, span) {
            Converted::Done(done) => return done,
            Converted::Pass(e) => e,
        };
        let e = match self.convert_optional(e, &from, to, span) {
            Converted::Done(done) => return done,
            Converted::Pass(e) => e,
        };
        let e = match self.convert_string(e, &from_b, to, span) {
            Converted::Done(done) => return done,
            Converted::Pass(e) => e,
        };
        match self.convert_numeric(e, &from, to, span) {
            Converted::Done(done) => done,
            Converted::Pass(e) => e,
        }
    }
}

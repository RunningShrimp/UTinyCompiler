use super::*;

impl<'s, 'a> Ck<'s, 'a> {
    /// Binds a reference target directly: identity, derived-to-base, and the
    /// const-reference case that may bind a converted temporary.
    pub(super) fn convert_reference(
        &mut self,
        e: CheckedExpr,
        from: &CppType,
        to: &CppType,
        span: &Span,
    ) -> Converted {
        // Reference target: bind directly
        if to.is_ref() {
            let inner = to.strip_ref();
            if from.strip_ref() == inner {
                return e.into();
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
                        }
                        .into();
                    }
                }
            }
            // const ref binds converted temporaries (e.g. const char* -> std::string)
            if let CppType::LValueRef { is_const: true, .. } = to {
                let conv = self.convert(e, inner, span);
                return conv.into();
            }
            return e.into();
        }
        Converted::Pass(e)
    }

    /// Upcasts std::unique_ptr<Derived> to std::unique_ptr<Base> and the shared
    /// pointer equivalent.
    pub(super) fn convert_smart_pointer_upcast(
        &mut self,
        e: CheckedExpr,
        from_b: &CppType,
        to: &CppType,
        span: &Span,
    ) -> Converted {
        if let (CppType::Class(fc), CppType::Class(tc)) = (from_b, to) {
            if fc != tc {
                let from_stl = self.s.classes.get(fc).and_then(|c| c.stl_kind.clone());
                let to_stl = self.s.classes.get(tc).and_then(|c| c.stl_kind.clone());
                if let (Some(from_k), Some(to_k)) = (from_stl, to_stl) {
                    match (&from_k, &to_k) {
                        (StlKind::UniquePtr(fe), StlKind::UniquePtr(te))
                        | (StlKind::SharedPtr(fe), StlKind::SharedPtr(te)) => {
                            let fcn = match fe {
                                CppType::Class(n) => n.clone(),
                                _ => return e.into(),
                            };
                            let tcn = match te {
                                CppType::Class(n) => n.clone(),
                                _ => return e.into(),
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
                                }
                                .into();
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        Converted::Pass(e)
    }

    /// Converts a pointer to a derived class into a pointer to a base class.
    pub(super) fn convert_derived_ptr(
        &mut self,
        e: CheckedExpr,
        from: &CppType,
        to: &CppType,
        span: &Span,
    ) -> Converted {
        // Derived ptr -> base ptr (compare pointee classes)
        if let (CppType::Pointer { pointee: fp, .. }, CppType::Pointer { pointee: tp, .. }) =
            (from, to)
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
                        }
                        .into();
                    }
                }
            }
            return e.into();
        }
        Converted::Pass(e)
    }
}

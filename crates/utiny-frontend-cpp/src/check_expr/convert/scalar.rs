use super::*;

impl<'s, 'a> Ck<'s, 'a> {
    /// Wraps a value into std::optional<T> or builds nullopt.
    pub(super) fn convert_optional(
        &mut self,
        e: CheckedExpr,
        from: &CppType,
        to: &CppType,
        span: &Span,
    ) -> Converted {
        // std::optional<T> from T or nullopt
        if let CppType::Class(cn) = to {
            if let Some(StlKind::Optional(inner)) =
                self.s.classes.get(cn).and_then(|c| c.stl_kind.clone())
            {
                if matches!(from, CppType::Class(rc) if rc == "std::nullopt_t") {
                    return CheckedExpr {
                        kind: CheckedExprKind::StlOp {
                            op: StlCallOp::OptNone(inner),
                            args: vec![],
                        },
                        ty: to.clone(),
                        cat: ValueCat::PRValue,
                        span: span.clone(),
                    }
                    .into();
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
                    }
                    .into();
                }
            }
        }
        Converted::Pass(e)
    }

    /// Converts std::string to const char* and back.
    pub(super) fn convert_string(
        &mut self,
        e: CheckedExpr,
        from_b: &CppType,
        to: &CppType,
        span: &Span,
    ) -> Converted {
        // std::string -> const char*
        let from_is_str =
            matches!(from_b, CppType::Class(cn) if cn == "std::string" || cn == "std::string_view");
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
            }
            .into();
        }
        // const char* -> std::string
        let to_is_string =
            matches!(to, CppType::Class(cn) if cn == "std::string" || cn == "std::string_view");
        if to_is_string {
            let from_is_str = matches!(from_b, CppType::Class(cn) if cn == "std::string" || cn == "std::string_view");
            if from_is_str {
                return e.into();
            }
            return self.to_string_type(e, span).into();
        }
        Converted::Pass(e)
    }

    /// Converts between arithmetic, enum, and pointer-to-bool targets and warns
    /// about implicit narrowing.
    pub(super) fn convert_numeric(
        &mut self,
        e: CheckedExpr,
        from: &CppType,
        to: &CppType,
        span: &Span,
    ) -> Converted {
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
                    from: from.clone(),
                    to: to.clone(),
                },
                ty: to.clone(),
                cat: ValueCat::PRValue,
                span: span.clone(),
            }
            .into();
        }
        Converted::Pass(e)
    }
}

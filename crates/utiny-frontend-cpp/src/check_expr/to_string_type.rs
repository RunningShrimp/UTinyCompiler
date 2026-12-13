use super::*;

// ============================================================================
// Conversions & construction
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    #[allow(clippy::wrong_self_convention)]
    pub(crate) fn to_string_type(&mut self, e: CheckedExpr, span: &Span) -> CheckedExpr {
        let from = e.ty.clone();
        match &from {
            CppType::Class(cn) if cn == "std::string" || cn == "std::string_view" => e,
            CppType::Pointer { pointee, .. } if matches!(**pointee, CppType::Char) => CheckedExpr {
                kind: CheckedExprKind::StlOp {
                    op: StlCallOp::StrFromCStr,
                    args: vec![e],
                },
                ty: CppType::Class("std::string".to_owned()),
                cat: ValueCat::PRValue,
                span: span.clone(),
            },
            _ => {
                // Literal strings are already typed std::string
                if matches!(e.kind, CheckedExprKind::StrLit(_)) {
                    CheckedExpr {
                        ty: CppType::Class("std::string".to_owned()),
                        ..e
                    }
                } else {
                    self.err(
                        "E-CPP-BIND",
                        span,
                        format!("cannot convert '{}' to std::string", from.display()),
                        "use a string literal, std::string, or const char* value",
                    );
                    self.error_expr(span)
                }
            }
        }
    }

    pub(crate) fn class_has_user_copy_ctor(&mut self, cn: &str) -> bool {
        self.s.classes.get(cn).is_some_and(|ci| {
            ci.methods.iter().any(|m| {
                m.is_ctor
                    && m.params.len() == 1
                    && m.params[0].strip_ref() == &CppType::Class(cn.to_owned())
            })
        })
    }

    pub(crate) fn resolve_ctor(
        &mut self,
        cname: &str,
        args: &mut Vec<CheckedExpr>,
        span: &Span,
    ) -> Option<String> {
        let ctors: Vec<MethodInfo> = self
            .s
            .classes
            .get(cname)
            .map(|ci| {
                ci.methods
                    .iter()
                    .filter(|m| m.is_ctor)
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if ctors.is_empty() {
            // Implicit default ctor when zero args
            if args.is_empty() {
                return None;
            }
            // Aggregate copy: single arg of same type
            if args.len() == 1 && args[0].ty.strip_ref() == &CppType::Class(cname.to_owned()) {
                return None;
            }
            return None;
        }
        let mut viable: Vec<(u8, MethodInfo)> = Vec::new();
        for m in &ctors {
            if args.len() < m.min_args || args.len() > m.params.len() {
                continue;
            }
            let mut worst = 0u8;
            let mut ok = true;
            for (i, a) in args.iter().enumerate() {
                // StrLit decays to char-pointer before ctor param matching
                // (C++ [lex.string]/[conv.array]) — same rank-2 as overload.
                let rank = if crate::check_expr::overload_helpers::is_strlit_to_char_pointer(
                    a,
                    &m.params[i],
                ) {
                    Some(2u8)
                } else {
                    self.conv_rank_cat(&a.ty, &m.params[i], a.cat)
                };
                match rank {
                    Some(r) => worst = worst.max(r),
                    None => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                viable.push((worst, m.clone()));
            }
        }
        viable.sort_by_key(|(r, _)| *r);
        let best = viable.first().map(|(r, _)| *r);
        let top: Vec<MethodInfo> = viable
            .into_iter()
            .filter(|(r, _)| Some(*r) == best)
            .map(|(_, m)| m)
            .collect();
        if top.len() > 1 {
            let related: Vec<utiny_core::diagnostic::RelatedSpan> = top
                .iter()
                .map(|m| {
                    utiny_core::diagnostic::RelatedSpan::new(
                        self.s.file.to_owned(),
                        m.span.start,
                        m.span.end,
                        format!("candidate: {}", m.display_sig),
                    )
                })
                .collect();
            self.err_rel(
                "E-CPP-OVERLOAD-AMBIGUOUS",
                span,
                format!("call to constructor of '{cname}' is ambiguous"),
                "cast an argument or add an exact constructor to disambiguate",
                related,
            );
            return None;
        }
        let m = top.into_iter().next()?;
        // Default args
        for (_, d) in m.default_args.iter().enumerate().skip(args.len()) {
            if let Some(dx) = d {
                args.push(dx.clone());
            }
        }
        let params = m.params.clone();
        for (i, a) in args.iter_mut().enumerate() {
            *a = self.convert(
                std::mem::replace(a, self.error_expr(span)),
                &params[i],
                span,
            );
        }
        Some(m.mangled)
    }
}

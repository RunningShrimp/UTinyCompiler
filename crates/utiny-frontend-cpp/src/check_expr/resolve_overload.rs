use super::*;

// ============================================================================
// Calls, overload resolution, member access, indexing, casts
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn resolve_overload(
        &mut self,
        label: &str,
        overloads: &[FreeFuncInfo],
        args: Vec<CheckedExpr>,
        span: &Span,
        emit: bool,
    ) -> CheckedExpr {
        let mut viable: Vec<(u8, &FreeFuncInfo)> = Vec::new();
        let mut rejected: Vec<(&FreeFuncInfo, String)> = Vec::new();
        for f in overloads {
            if f.is_deleted {
                // Deleted functions participate and produce E-CPP-DELETED-FN if chosen.
            }
            if args.len() < f.min_args || args.len() > f.params.len() {
                rejected.push((
                    f,
                    format!("expects {} argument(s), got {}", f.params.len(), args.len()),
                ));
                continue;
            }
            let mut worst: u8 = 0;
            let mut ok = true;
            for (i, a) in args.iter().enumerate() {
                // [conv.array]/[lex.string]: a string literal decays to a
                // pointer to its char element type — rank as an exact-ish
                // match (2) ahead of arbitrary pointer conversions.
                let r = if is_strlit_to_char_pointer(a, &f.params[i])
                    || is_array_to_pointer_param(a, &f.params[i])
                {
                    Some(2u8)
                } else if Self::udc_target_class(&f.params[i]).is_some()
                    && self.udc_ctor_viable(a, &f.params[i])
                {
                    // [class.conv.ctor]: literal strings arrive pre-typed
                    // std::string, so the usable-kind gate lives inside
                    // udc_ctor_viable; the door only needs a target class
                    // (bare or reference-wrapped).
                    Some(4u8)
                } else {
                    self.conv_rank_cat(&a.ty, &f.params[i], a.cat)
                };
                match r {
                    Some(rank) => worst = worst.max(rank),
                    None => {
                        rejected.push((
                            f,
                            format!(
                                "argument {} ('{}') cannot convert to '{}'",
                                i + 1,
                                a.ty.display(),
                                f.params[i].display()
                            ),
                        ));
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                viable.push((worst, f));
            }
        }
        viable.sort_by_key(|(r, _)| *r);
        let best = viable.first().map(|(r, _)| *r);
        let top: Vec<&FreeFuncInfo> = viable
            .iter()
            .filter(|(r, _)| Some(*r) == best)
            .map(|(_, f)| *f)
            .collect();
        if top.len() > 1 {
            let related: Vec<utiny_core::diagnostic::RelatedSpan> = top
                .iter()
                .map(|f| {
                    utiny_core::diagnostic::RelatedSpan::new(
                        self.s.file.to_owned(),
                        f.span.start,
                        f.span.end,
                        format!("candidate: {}", f.display_sig),
                    )
                })
                .collect();
            self.err_rel(
                "E-CPP-OVERLOAD-AMBIGUOUS",
                span,
                format!("call to overloaded function '{label}' is ambiguous"),
                "cast an argument or add an exact overload to disambiguate",
                related,
            );
            return self.error_expr(span);
        }
        let Some(f) = top.first() else {
            let args_disp = args
                .iter()
                .map(|a| a.ty.display())
                .collect::<Vec<_>>()
                .join(", ");
            if emit {
                self.emit_no_match(label, span, &args_disp);
            }
            return self.error_expr(span);
        };
        let f = *f;
        if f.is_deleted {
            self.err_rel(
                "E-CPP-DELETED-FN",
                span,
                format!("call to deleted function '{}'", f.display_sig),
                "choose a non-deleted overload (e.g., move instead of copy)",
                vec![utiny_core::diagnostic::RelatedSpan::new(
                    self.s.file.to_owned(),
                    f.span.start,
                    f.span.end,
                    "marked `= delete` here".to_owned(),
                )],
            );
            return self.error_expr(span);
        }
        // Default arguments
        let mut args = args;
        for (i, d) in f.default_args.iter().enumerate().skip(args.len()) {
            if let Some(dexpr) = d {
                let ce = self.expr(dexpr);
                args.push(self.convert(ce, &f.params[i], span));
            }
        }
        let conv: Vec<CheckedExpr> = args
            .into_iter()
            .enumerate()
            .map(|(i, a)| {
                if let Some(udc) = self.udc_convert_arg(&a, &f.params[i], span) {
                    return udc;
                }
                if is_strlit_to_char_pointer(&a, &f.params[i])
                    || is_array_to_pointer_param(&a, &f.params[i])
                {
                    // Retag only: lowering emits ConstString, whose value is
                    // already the address of the literal's char storage; a
                    // decayed array field load likewise yields its base
                    // address through the pointer-typed view.
                    return CheckedExpr {
                        ty: f.params[i].clone(),
                        ..a
                    };
                }
                self.convert(a, &f.params[i], span)
            })
            .collect();
        CheckedExpr {
            kind: CheckedExprKind::CallDirect {
                mangled: f.mangled.clone(),
                args: conv,
            },
            ty: f.ret_type.clone(),
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }

    /// Shared [temp.deduct] miss emission: one canonical message for the
    /// speculative suppress-and-reemit flow in `call_named`.
    pub(crate) fn emit_no_match(&mut self, label: &str, span: &Span, tys: &str) {
        self.err_rel(
            "E-CPP-OVERLOAD-NO-MATCH",
            span,
            format!("no matching overload of '{label}' for arguments ({tys})"),
            "inspect the candidate signatures and mismatch reasons",
            vec![],
        );
    }
}

/// StrLit actual participating in char-pointer parameter matching
/// (C++ [conv.array]/[lex.string]: a string literal decays to a pointer to
/// its char element type). Shared with the member-call path.
pub(crate) fn is_strlit_to_char_pointer(a: &CheckedExpr, param: &CppType) -> bool {
    matches!(a.kind, CheckedExprKind::StrLit(_))
        && matches!(param, CppType::Pointer { pointee, .. } if matches!(**pointee, CppType::Char))
}
/// Array argument decaying to a pointer-to-element parameter
/// (C++ [conv.array]/[temp.deduct.call]): rank-2 decay like string literals.
pub(crate) fn is_array_to_pointer_param(a: &CheckedExpr, param: &CppType) -> bool {
    if let CppType::Array { elem, .. } = &a.ty {
        matches!(param, CppType::Pointer { pointee, .. } if **pointee == **elem)
    } else {
        false
    }
}
impl<'s, 'a> Ck<'s, 'a> {
    /// Best conversion rank over all viable non-template overloads,
    /// computed read-only (no diagnostics). Some(0) = an exact match
    /// exists; None = no viable overload. Used by `call_named` for the
    /// [over.match.best] template-vs-non-template ordering probe.
    pub(crate) fn best_overload_rank(
        &mut self,
        overloads: &[FreeFuncInfo],
        args: &[CheckedExpr],
    ) -> Option<u8> {
        let mut best: Option<u8> = None;
        for f in overloads {
            if args.len() < f.min_args || args.len() > f.params.len() {
                continue;
            }
            let mut worst: u8 = 0;
            let mut ok = true;
            for (i, a) in args.iter().enumerate() {
                let r = if is_strlit_to_char_pointer(a, &f.params[i])
                    || is_array_to_pointer_param(a, &f.params[i])
                {
                    Some(2u8)
                } else if Self::udc_target_class(&f.params[i]).is_some()
                    && self.udc_ctor_viable(a, &f.params[i])
                {
                    Some(4u8)
                } else {
                    self.conv_rank_cat(&a.ty, &f.params[i], a.cat)
                };
                match r {
                    Some(rank) => worst = worst.max(rank),
                    None => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                best = Some(match best {
                    Some(b) => b.min(worst),
                    None => worst,
                });
            }
        }
        best
    }

    pub(crate) fn udc_ctor_viable(&mut self, a: &CheckedExpr, param: &CppType) -> bool {
        let Some(cname) = Self::udc_target_class(param) else {
            return false;
        };
        let usable = matches!(a.ty, CppType::Pointer { .. } | CppType::Bool)
            || matches!(a.kind, CheckedExprKind::StrLit(_));
        if !usable {
            return false;
        }
        let mut probe = vec![a.clone()];
        self.resolve_ctor(&cname, &mut probe, &a.span).is_some()
    }
}

/// UDC conversion ([over.matches.funcs]): wrap the argument in the class
/// parameter's single-argument constructor (`Construct` mirrors the explicit
/// ctor-call path, C++ [conv.array]/[class.conv.ctor]).
impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn udc_convert_arg(
        &mut self,
        a: &CheckedExpr,
        param: &CppType,
        span: &Span,
    ) -> Option<CheckedExpr> {
        let cname = Self::udc_target_class(param)?;
        if !self.udc_ctor_viable(a, param) {
            return None;
        }
        let mut cargs = vec![a.clone()];
        let ctor = self.resolve_ctor(&cname, &mut cargs, span)?;
        Some(CheckedExpr {
            kind: CheckedExprKind::Construct {
                class_name: cname.clone(),
                ctor_mangled: Some(ctor),
                args: cargs,
                is_aggregate: false,
            },
            ty: param.clone(),
            cat: ValueCat::PRValue,
            span: a.span.clone(),
        })
    }

    /// Unwraps reference wrappers to the target class name for UDC matching
    /// (`const SV&` params participate in ctor conversion, C++
    /// [over.ics.ref]/[class.conv.ctor]).
    pub(crate) fn udc_target_class(param: &CppType) -> Option<String> {
        match param {
            CppType::Class(c) => Some(c.clone()),
            CppType::LValueRef { inner, .. } => match &**inner {
                CppType::Class(c) => Some(c.clone()),
                _ => None,
            },
            CppType::RValueRef { inner, .. } => match &**inner {
                CppType::Class(c) => Some(c.clone()),
                _ => None,
            },
            _ => None,
        }
    }
}

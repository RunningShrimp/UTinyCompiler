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
                let r = self.conv_rank_cat(&a.ty, &f.params[i], a.cat);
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
            let related: Vec<utiny_core::diagnostic::RelatedSpan> = rejected
                .iter()
                .map(|(f, why)| {
                    utiny_core::diagnostic::RelatedSpan::new(
                        self.s.file.to_owned(),
                        f.span.start,
                        f.span.end,
                        format!("not viable: {} — {}", f.display_sig, why),
                    )
                })
                .collect();
            let args_disp = args
                .iter()
                .map(|a| a.ty.display())
                .collect::<Vec<_>>()
                .join(", ");
            self.err_rel(
                "E-CPP-OVERLOAD-NO-MATCH",
                span,
                format!("no matching overload of '{label}' for arguments ({args_disp})"),
                "inspect the listed candidate signatures and mismatch reasons",
                related,
            );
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
            .map(|(i, a)| self.convert(a, &f.params[i], span))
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
}

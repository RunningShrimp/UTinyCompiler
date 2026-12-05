use super::*;

// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    pub(super) fn check_index(&mut self, receiver: &Expr, index: &Expr, span: &SourceSpan) -> Ty {
        let rt = self.check_expr(receiver, None);
        // Range indexing: `&s[3..]`, `arr[a..b]`.
        if matches!(index.kind, ExprKind::Range { .. }) {
            let (start, end, _inc) = match &index.kind {
                ExprKind::Range {
                    start,
                    end,
                    inclusive,
                } => (start, end, inclusive),
                _ => unreachable!(),
            };
            if let Some(s) = start {
                self.check_expr(s, None);
            }
            if let Some(e) = end {
                self.check_expr(e, None);
            }
            return match &rt {
                Ty::Ref { inner, mutable, .. }
                    if matches!(inner.as_ref(), Ty::Str) || rt == Ty::String =>
                {
                    let _ = mutable;
                    Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: Box::new(Ty::Str),
                    }
                }
                Ty::String => Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(Ty::Str),
                },
                Ty::Ref { inner, mutable, .. } => match inner.as_ref() {
                    Ty::Slice(e) | Ty::Vec(e) => Ty::Ref {
                        mutable: *mutable,
                        lifetime: None,
                        inner: Box::new(Ty::Slice(e.clone())),
                    },
                    Ty::Array { elem, .. } => Ty::Ref {
                        mutable: *mutable,
                        lifetime: None,
                        inner: Box::new(Ty::Slice(elem.clone())),
                    },
                    Ty::Str => Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: Box::new(Ty::Str),
                    },
                    _ => {
                        self.error(err_span(
                            "E-RUST-TYPE",
                            "type_check",
                            format!("cannot slice-index `{}`", rt.display_in(self.prog)),
                            span,
                            "range indexing requires slices, arrays, vectors, or strings",
                        ));
                        Ty::Error
                    }
                },
                Ty::Vec(e) | Ty::Slice(e) => Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(Ty::Slice(e.clone())),
                },
                Ty::Array { elem, .. } => Ty::Ref {
                    mutable: false,
                    lifetime: None,
                    inner: Box::new(Ty::Slice(elem.clone())),
                },
                _ => {
                    if !matches!(rt, Ty::Error | Ty::Infer) {
                        self.error(err_span(
                            "E-RUST-TYPE",
                            "type_check",
                            format!("cannot slice-index `{}`", rt.display_in(self.prog)),
                            span,
                            "range indexing requires slices, arrays, vectors, or strings",
                        ));
                    }
                    Ty::Error
                }
            };
        }
        let it = self.check_expr(index, None);
        let base = peel_refs_ty(&rt);
        match &base {
            Ty::Array { elem, len } => {
                // Const bounds check.
                if let Some(v) = const_eval_int_prog(self.prog, index, &self.module) {
                    if v < 0 || v >= (*len as i128) {
                        let mut d = err_span(
                            "E-RUST-CONST-BOUNDS",
                            "type_check",
                            format!("index out of bounds: the len is {len} but the index is {v}"),
                            &index.span,
                            "keep constant indices within `0..len`",
                        );
                        d.related.push(RelatedSpan::new(
                            receiver.span.file.clone(),
                            receiver.span.start,
                            receiver.span.end,
                            format!("array of type `[{}; {len}]`", elem.display_in(self.prog)),
                        ));
                        self.error(d);
                    }
                }
                if !it.is_int() && !matches!(it, Ty::Error | Ty::Infer) {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        "slice indices must be integers",
                        &index.span,
                        "use an integer index",
                    ));
                }
                (**elem).clone()
            }
            Ty::Slice(e) | Ty::Vec(e) => (**e).clone(),
            Ty::BTreeMap(k, v) | Ty::HashMap(k, v) => {
                self.unify_or_report(k, &it, &index.span);
                (**v).clone()
            }
            _ => {
                if !matches!(base, Ty::Error | Ty::Infer) {
                    self.error(err_span(
                        "E-RUST-TYPE",
                        "type_check",
                        format!("cannot index into `{}`", rt.display_in(self.prog)),
                        span,
                        "indexing requires arrays, slices, vectors, or maps",
                    ));
                }
                Ty::Error
            }
        }
    }

    pub(super) fn check_try(&mut self, inner: &Expr, span: &SourceSpan) -> Ty {
        let it = self.check_expr(inner, None);
        let ret = self.ret_ty.clone();
        match &it {
            Ty::Option(t) => match &ret {
                Ty::Option(_) => (**t).clone(),
                _ => {
                    let mut d = err_span(
                        "E-RUST-TRY-TYPE",
                        "type_check",
                        format!(
                            "the `?` operator can only be used on `Option` in a function returning `Option` (this function returns `{}`)",
                            ret.display_in(self.prog)
                        ),
                        span,
                        "change the function return type to `Option` or handle the `None` case explicitly",
                    );
                    if let Some(rs) = &self.fdef().ret_span {
                        d.related.push(RelatedSpan::new(
                            rs.file.clone(),
                            rs.start,
                            rs.end,
                            format!("this function returns `{}`", ret.display_in(self.prog)),
                        ));
                    }
                    self.error(d);
                    (**t).clone()
                }
            },
            Ty::Result(t, e) => match &ret {
                Ty::Result(_, re) => {
                    let compatible = re.strip_lifetimes() == e.strip_lifetimes()
                        || self.prog.implements_trait_name(e, "Into")
                        || e.strip_lifetimes() == Ty::String
                        || matches!(re.strip_lifetimes(), Ty::String);
                    if !compatible {
                        let mut d = err_span(
                            "E-RUST-TRY-TYPE",
                            "type_check",
                            format!(
                                "the `?` operator cannot convert `{}` into the function error type `{}`",
                                e.display_in(self.prog),
                                re.display_in(self.prog)
                            ),
                            span,
                            "convert the error with `.map_err(...)` or change the function return type",
                        );
                        if let Some(rs) = &self.fdef().ret_span {
                            d.related.push(RelatedSpan::new(
                                rs.file.clone(),
                                rs.start,
                                rs.end,
                                format!("this function returns `{}`", ret.display_in(self.prog)),
                            ));
                        }
                        self.error(d);
                    }
                    (**t).clone()
                }
                _ => {
                    let mut d = err_span(
                        "E-RUST-TRY-TYPE",
                        "type_check",
                        format!(
                            "the `?` operator can only be used on `Result` in a function returning `Result` (this function returns `{}`)",
                            ret.display_in(self.prog)
                        ),
                        span,
                        "change the function return type to `Result` or handle the error explicitly",
                    );
                    if let Some(rs) = &self.fdef().ret_span {
                        d.related.push(RelatedSpan::new(
                            rs.file.clone(),
                            rs.start,
                            rs.end,
                            format!("this function returns `{}`", ret.display_in(self.prog)),
                        ));
                    }
                    self.error(d);
                    (**t).clone()
                }
            },
            _ => {
                if !matches!(it, Ty::Error | Ty::Infer) {
                    self.error(err_span(
                        "E-RUST-TRY-TYPE",
                        "type_check",
                        format!(
                            "the `?` operator requires `Option` or `Result`, found `{}`",
                            it.display_in(self.prog)
                        ),
                        span,
                        "apply `?` only to `Option` or `Result` values",
                    ));
                }
                Ty::Error
            }
        }
    }

    pub(super) fn check_match(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        _span: &SourceSpan,
        expected: Option<&Ty>,
    ) -> Ty {
        let st = self.check_expr(scrutinee, None);
        // Exhaustiveness matrix + unreachable arms (skip in silent instantiation rechecks).
        if !self.silent {
            check_match_exhaustiveness(self.prog, &st, &scrutinee.span, arms, self.bag);
        }
        let mut result: Option<Ty> = expected.cloned();
        let mut all_div = !arms.is_empty();
        for arm in arms {
            let saved = self.diverges;
            self.diverges = false;
            self.push_scope();
            self.check_pattern_with_scrut_mode(&arm.pat, &st);
            if let Some(g) = &arm.guard {
                let gt = self.check_expr(g, None);
                self.unify_or_report(&Ty::Bool, &gt, &g.span);
            }
            let bt = self.check_expr(&arm.body, result.as_ref());
            let arm_div = self.diverges || bt == Ty::Never;
            all_div &= arm_div;
            result = Some(match (&result, &bt) {
                (Some(r), Ty::Never) => r.clone(),
                (Some(r), t) => self.unify_or_report(&r.clone(), t, &arm.body.span),
                (None, t) => t.clone(),
            });
            self.pop_scope();
            self.diverges = saved;
        }
        if all_div {
            self.diverges = true;
        }
        result.unwrap_or(Ty::Unit)
    }
}

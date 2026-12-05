use super::*;

// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    pub(super) fn check_closure_call(
        &mut self,
        callee: &Expr,
        ct: &Ty,
        args: &[Expr],
        span: &SourceSpan,
    ) -> Ty {
        let (params, ret) = match ct {
            Ty::Closure { params, ret, .. } | Ty::FnPtr { params, ret } => {
                (params.clone(), (**ret).clone())
            }
            Ty::Error => (Vec::new(), Ty::Error),
            _ => {
                self.error(err_span(
                    "E-RUST-TYPE",
                    "type_check",
                    format!("cannot call value of type `{}`", ct.display_in(self.prog)),
                    &callee.span,
                    "only functions and closures are callable",
                ));
                (Vec::new(), Ty::Error)
            }
        };
        for (i, a) in args.iter().enumerate() {
            let expected = params.get(i).cloned();
            self.check_expr(a, expected.as_ref());
        }
        self.record_call(span, Callee::Closure { ty: ct.clone() });
        ret
    }

    /// Checks a call to a known fn, performing generic inference + trait bound validation.
    pub(super) fn check_fn_call(
        &mut self,
        fid: FnId,
        args: &[Expr],
        span: &SourceSpan,
        callee_span: &SourceSpan,
        _expected: Option<&Ty>,
    ) -> Ty {
        let fdef = self.prog.fns[fid].clone();
        let mut subst_map: BTreeMap<String, Ty> = BTreeMap::new();
        let self_offset = usize::from(fdef.has_self);
        for (i, a) in args.iter().enumerate() {
            let pi = i + self_offset;
            let declared = fdef.param_tys.get(pi).cloned();
            match declared {
                Some(d) => {
                    let d = d.subst(&self.subst);
                    let expected_d = d.subst(&subst_map);
                    // With type params present, infer first (bounds validate the concrete type).
                    let got = if ty_contains_param(&expected_d, &fdef.type_params) {
                        self.check_expr(a, None)
                    } else {
                        self.check_expr(a, Some(&expected_d))
                    };
                    // Unsizing coercions (`&Vec<T>` -> `&[T]`, `&String` -> `&str`)
                    // hide the element type behind a different container; bind
                    // generic params through the coerced view of the argument.
                    let bind_got = coerce_view(&d, &got).unwrap_or_else(|| got.clone());
                    collect_infer_bindings(&d, &bind_got, &fdef.type_params, &mut subst_map);
                    // Retry with inferred bindings for coercion recording.
                    if !subst_map.is_empty() {
                        let refined = d.subst(&subst_map);
                        if refined != expected_d {
                            self.try_record_coercion(a, &got, &refined);
                        }
                    } else if can_coerce(self.prog, &got, &expected_d)
                        && self.unify(&got, &expected_d).is_none()
                    {
                        // No generic params to infer, but a deref/unsizing coercion applies.
                        self.try_record_coercion(a, &got, &expected_d);
                    }
                }
                None => {
                    self.check_expr(a, None);
                }
            }
        }
        // Arity check.
        let want = fdef.param_tys.len() - self_offset;
        if args.len() != want {
            self.error(err_span(
                "E-RUST-TYPE",
                "type_check",
                format!(
                    "this function takes {want} argument(s) but {} were supplied",
                    args.len()
                ),
                span,
                "supply exactly the declared argument count",
            ));
        }
        // Trait bounds.
        let type_args: Vec<Ty> = fdef
            .type_params
            .iter()
            .map(|p| subst_map.get(p).cloned().unwrap_or(Ty::Infer))
            .collect();
        self.check_trait_bounds(&fdef, &type_args, span, callee_span);
        let mut fn_subst = make_subst(&fdef.type_params, &type_args);
        if let Some(st) = &fdef.owner_self_ty {
            fn_subst.insert("Self".to_owned(), st.clone());
        }
        let ret = fdef.ret_ty.subst(&fn_subst);
        self.record_call(
            span,
            Callee::Fn {
                id: fid,
                args: type_args,
            },
        );
        ret
    }

    fn try_record_coercion(&mut self, arg: &Expr, got: &Ty, refined: &Ty) {
        if self.unify(got, refined).is_none() && can_coerce(self.prog, got, refined) {
            self.out
                .coercions
                .insert(span_key(&arg.span), (got.clone(), refined.clone()));
        }
    }

    pub(super) fn check_trait_bounds(
        &mut self,
        fdef: &FnDef,
        type_args: &[Ty],
        span: &SourceSpan,
        _callee_span: &SourceSpan,
    ) {
        for b in &fdef.trait_bounds {
            let Some(pos) = fdef.type_params.iter().position(|p| p == &b.type_param) else {
                continue;
            };
            let concrete = type_args.get(pos).cloned().unwrap_or(Ty::Infer);
            if matches!(concrete, Ty::Infer | Ty::Error | Ty::TypeParam(_)) {
                continue;
            }
            let ok = match b.trait_id {
                Some(tid) => self.prog.implements_trait_id(&concrete, tid),
                None => self.prog.implements_trait_name(&concrete, &b.trait_name),
            };
            if !ok {
                let mut d = err_span(
                    "E-RUST-TRAIT-BOUND",
                    "type_check",
                    format!(
                        "the trait bound `{}: {}` is not satisfied",
                        concrete.display_in(self.prog),
                        b.trait_name
                    ),
                    span,
                    format!(
                        "implement `{}` for `{}`",
                        b.trait_name,
                        concrete.display_in(self.prog)
                    ),
                );
                d.related.push(RelatedSpan::new(
                    b.span.file.clone(),
                    b.span.start,
                    b.span.end,
                    format!(
                        "required by a bound declared here: `{}: {}`",
                        b.type_param, b.trait_name
                    ),
                ));
                if let Some(tid) = self
                    .prog
                    .traits
                    .iter()
                    .find(|t| t.name == b.trait_name)
                    .map(|t| t.id)
                {
                    let td = &self.prog.traits[tid];
                    d.related.push(RelatedSpan::new(
                        td.span.file.clone(),
                        td.span.start,
                        td.span.end,
                        format!("trait `{}` defined here", b.trait_name),
                    ));
                }
                if let Ty::Struct { id, .. } = &concrete {
                    let sd = &self.prog.structs[*id];
                    d.related.push(RelatedSpan::new(
                        sd.span.file.clone(),
                        sd.span.start,
                        sd.span.end,
                        format!("type `{}` defined here", sd.name),
                    ));
                }
                self.error(d);
            }
        }
    }
}

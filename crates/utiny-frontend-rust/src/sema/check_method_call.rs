use super::*;

// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    // ------------------------------------------------------------------
    // Method calls
    // ------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_method_call(
        &mut self,
        receiver: &Expr,
        method: &str,
        turbofish: &[GenericArg],
        args: &[Expr],
        method_span: &SourceSpan,
        span: &SourceSpan,
        expected: Option<&Ty>,
    ) -> Ty {
        let rt = self.check_expr(receiver, None);
        let base = peel_refs_ty(&rt);
        // Built-in receiver families.
        if let Some(res) = self.try_builtin_method(
            &rt,
            &base,
            receiver,
            method,
            turbofish,
            args,
            method_span,
            span,
            expected,
        ) {
            return res;
        }
        // Inherent impl methods.
        if let Some((fid, is_trait)) = self.find_method_on_ty(&base, method) {
            let _ = is_trait;
            return self.check_resolved_method_call(fid, rt, receiver, args, method_span, span);
        }
        // Trait methods via any impl.
        if let Some(fid) = self.find_trait_method_on_ty(&base, method) {
            return self.check_resolved_method_call(fid, rt, receiver, args, method_span, span);
        }
        // Trait default-method fallback: impl exists, method comes from trait (default body).
        if let Some((tid, msig)) = self.find_trait_default_on_ty(&base, method) {
            for a in args {
                self.check_expr(a, None);
            }
            self.record_call(
                span,
                Callee::TraitMethod {
                    trait_id: tid,
                    method: method.to_owned(),
                    recv: base.clone(),
                },
            );
            return msig.ret_ty.clone();
        }
        // TypeParam receiver: resolve through bounds.
        if let Ty::TypeParam(name) = &base {
            if let Some((tid, mname)) = self.bound_trait_method(name, method) {
                for a in args {
                    self.check_expr(a, None);
                }
                let tdef = &self.prog.traits[tid];
                let msig = tdef.methods.iter().find(|m| m.name == mname).unwrap();
                self.record_call(
                    span,
                    Callee::TraitMethod {
                        trait_id: tid,
                        method: mname.clone(),
                        recv: base.clone(),
                    },
                );
                return msig.ret_ty.clone();
            }
        }
        // Dyn trait receiver (also through `Box<dyn Trait>` / `&Box<dyn Trait>`).
        let dyn_inner = match &base {
            Ty::DynTrait { trait_id, .. } => Some(*trait_id),
            Ty::Box(inner) | Ty::Rc(inner) => match inner.as_ref() {
                Ty::DynTrait { trait_id, .. } => Some(*trait_id),
                _ => None,
            },
            _ => None,
        };
        if let Some(trait_id) = dyn_inner {
            if let Some(msig) = self.trait_method_lookup(trait_id, method) {
                for a in args {
                    self.check_expr(a, None);
                }
                self.record_call(
                    span,
                    Callee::DynDispatch {
                        trait_id,
                        method: method.to_owned(),
                    },
                );
                return msig.ret_ty.clone();
            }
        }
        if matches!(base, Ty::Error | Ty::Infer) {
            for a in args {
                self.check_expr(a, None);
            }
            return Ty::Error;
        }
        let _ = method_span;
        self.error(err_span(
            "E-RUST-BIND",
            "type_check",
            format!(
                "no method named `{method}` found for type `{}`",
                rt.display_in(self.prog)
            ),
            method_span,
            "check the method name or import the trait that provides it",
        ));
        for a in args {
            self.check_expr(a, None);
        }
        Ty::Error
    }

    fn check_resolved_method_call(
        &mut self,
        fid: FnId,
        receiver_ty: Ty,
        receiver: &Expr,
        args: &[Expr],
        _method_span: &SourceSpan,
        span: &SourceSpan,
    ) -> Ty {
        let fdef = self.prog.fns[fid].clone();
        // Self param typing: receiver must match (autoref handled at lowering).
        let self_decl = fdef.param_tys.first().cloned().unwrap_or(Ty::Error);
        let mut subst_map: BTreeMap<String, Ty> = BTreeMap::new();
        // Bind impl-level and fn-level type params from receiver.
        if let Some(st) = &fdef.owner_self_ty {
            super::super::types::collect_type_bindings(
                st,
                &peel_refs_ty(&receiver_ty),
                &fdef.type_params,
                &mut subst_map,
            );
            if let Some(imp) = fdef.owner_impl.and_then(|i| self.prog.impls.get(i)) {
                let imp_params = imp.type_params.clone();
                super::super::types::collect_type_bindings(
                    st,
                    &peel_refs_ty(&receiver_ty),
                    &imp_params,
                    &mut subst_map,
                );
            }
        }
        let want_self = self_decl.subst(&subst_map);
        // Check receiver compatibility (deref/autoref coercions allowed).
        let recv_matches = self.unify(&receiver_ty, &want_self).is_some()
            || self
                .unify(
                    &Ty::Ref {
                        mutable: false,
                        lifetime: None,
                        inner: Box::new(receiver_ty.clone()),
                    },
                    &want_self,
                )
                .is_some()
            || self
                .unify(
                    &Ty::Ref {
                        mutable: true,
                        lifetime: None,
                        inner: Box::new(receiver_ty.clone()),
                    },
                    &want_self,
                )
                .is_some()
            || can_coerce(self.prog, &receiver_ty, &want_self);
        if !recv_matches && !matches!(receiver_ty, Ty::Error) {
            self.error(err_span(
                "E-RUST-TYPE",
                "type_check",
                format!(
                    "mismatched receiver type: expected `{}`, found `{}`",
                    want_self.display_in(self.prog),
                    receiver_ty.display_in(self.prog)
                ),
                &receiver.span,
                "adjust the receiver with `&`, `&mut`, or an explicit dereference",
            ));
        }
        // Args.
        let self_offset = usize::from(fdef.has_self);
        for (i, a) in args.iter().enumerate() {
            let pi = i + self_offset;
            if let Some(d) = fdef.param_tys.get(pi) {
                let d = d.subst(&subst_map);
                let got = self.check_expr(a, Some(&d));
                collect_infer_bindings(&d, &got, &fdef.type_params, &mut subst_map);
            } else {
                self.check_expr(a, None);
            }
        }
        let type_args: Vec<Ty> = fdef
            .type_params
            .iter()
            .map(|p| subst_map.get(p).cloned().unwrap_or(Ty::Infer))
            .collect();
        self.check_trait_bounds(&fdef, &type_args, span, span);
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
}

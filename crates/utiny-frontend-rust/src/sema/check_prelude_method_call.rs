use super::*;

// ============================================================================
// Expression checking
// ============================================================================

impl<'a> FnChecker<'a> {
    /// Calls a free prelude fn as a method (receiver becomes the first argument).
    pub(super) fn check_prelude_method_call(
        &mut self,
        fid: FnId,
        receiver: &Expr,
        args: &[Expr],
        span: &SourceSpan,
    ) -> Ty {
        let fdef = self.prog.fns[fid].clone();
        let mut subst_map: BTreeMap<String, Ty> = BTreeMap::new();
        let mut all_args: Vec<&Expr> = vec![receiver];
        all_args.extend(args.iter());
        for (i, a) in all_args.iter().enumerate() {
            let declared = fdef.param_tys.get(i).cloned();
            match declared {
                Some(d) => {
                    let expected_d = d.subst(&subst_map);
                    let got = self.check_expr(a, None);
                    // Method receiver autoref / deref coercion.
                    if i == 0 && self.unify(&got, &expected_d).is_none() {
                        if can_coerce(self.prog, &got, &expected_d) {
                            self.out
                                .coercions
                                .insert(span_key(&a.span), (got.clone(), expected_d.clone()));
                            continue;
                        }
                        if let Ty::Ref { inner, .. } = &expected_d {
                            if super::super::types::collect_type_bindings(
                                inner,
                                &got,
                                &fdef.type_params,
                                &mut subst_map,
                            ) {
                                continue;
                            }
                            // Autoref + deref coercion (`String` -> `&str`, `Vec<T>` -> `&[T]`).
                            let autoref_ty = Ty::Ref {
                                mutable: false,
                                lifetime: None,
                                inner: Box::new(got.clone()),
                            };
                            if can_coerce(self.prog, &autoref_ty, &expected_d) {
                                self.out.coercions.insert(
                                    span_key(&a.span),
                                    (autoref_ty.clone(), expected_d.clone()),
                                );
                                continue;
                            }
                        }
                        self.unify_or_report_origin(&expected_d, &got, &a.span, &a.origin);
                    }
                    collect_infer_bindings(&d, &got, &fdef.type_params, &mut subst_map);
                }
                None => {
                    self.check_expr(a, None);
                }
            }
        }
        let type_args: Vec<Ty> = fdef
            .type_params
            .iter()
            .map(|p| subst_map.get(p).cloned().unwrap_or(Ty::Infer))
            .collect();
        self.check_trait_bounds(&fdef, &type_args, span, span);
        let mut full_subst = make_subst(&fdef.type_params, &type_args);
        if let Some(st) = &fdef.owner_self_ty {
            full_subst.insert("Self".to_owned(), st.clone());
        }
        let ret = fdef.ret_ty.subst(&full_subst);
        self.record_call(
            span,
            Callee::Fn {
                id: fid,
                args: type_args,
            },
        );
        ret
    }

    /// Inherent + deref-target method lookup.
    pub(super) fn find_method_on_ty(&self, base: &Ty, method: &str) -> Option<(FnId, bool)> {
        for imp in &self.prog.impls {
            if imp.trait_id.is_some() {
                continue;
            }
            if super::super::types::ty_matches_impl_self(base, &imp.self_ty, &imp.type_params) {
                if let Some(&fid) = imp.methods.get(method) {
                    return Some((fid, false));
                }
            }
        }
        None
    }

    pub(super) fn find_trait_method_on_ty(&self, base: &Ty, method: &str) -> Option<FnId> {
        for imp in &self.prog.impls {
            if imp.trait_id.is_none() {
                continue;
            }
            if super::super::types::ty_matches_impl_self(base, &imp.self_ty, &imp.type_params) {
                if let Some(&fid) = imp.methods.get(method) {
                    return Some(fid);
                }
                // Default methods on the trait.
                if let Some(tid) = imp.trait_id {
                    let tdef = &self.prog.traits[tid];
                    if tdef.methods.iter().any(|m| m.name == method) {
                        // Synthesize a call through the trait: resolve at lowering.
                        // Represented as the first impl fn id is wrong; return None and let
                        // caller use TraitMethod path instead.
                        return None;
                    }
                }
            }
        }
        None
    }

    pub(super) fn bound_trait_method(
        &self,
        param: &str,
        method: &str,
    ) -> Option<(TraitId, String)> {
        let fdef = self.fdef();
        // Own fn bounds.
        for b in &fdef.trait_bounds {
            if b.type_param == *param {
                if let Some(tid) = b.trait_id.or_else(|| {
                    self.prog
                        .traits
                        .iter()
                        .find(|t| t.name == b.trait_name)
                        .map(|t| t.id)
                }) {
                    if let Some(m) = self.trait_method_lookup(tid, method) {
                        return Some((tid, m.name.clone()));
                    }
                }
            }
        }
        // Impl-level bounds (methods inside trait impls / inherent impls with generics).
        if let Some(iid) = fdef.owner_impl {
            let imp = &self.prog.impls[iid];
            for b in &imp.trait_bounds {
                if b.type_param == *param {
                    if let Some(tid) = b.trait_id.or_else(|| {
                        self.prog
                            .traits
                            .iter()
                            .find(|t| t.name == b.trait_name)
                            .map(|t| t.id)
                    }) {
                        if let Some(m) = self.trait_method_lookup(tid, method) {
                            return Some((tid, m.name.clone()));
                        }
                    }
                }
            }
        }
        // `Self` inside a trait default body resolves through the trait itself.
        if param == "Self" {
            if let Some(tid) = fdef.owner_trait_id {
                if let Some(m) = self.trait_method_lookup(tid, method) {
                    return Some((tid, m.name.clone()));
                }
            }
        }
        None
    }

    /// Finds a trait (with default body) implemented by `base` providing `method`.
    pub(super) fn find_trait_default_on_ty(
        &self,
        base: &Ty,
        method: &str,
    ) -> Option<(TraitId, TraitMethodSig)> {
        for imp in &self.prog.impls {
            let Some(tid) = imp.trait_id else {
                continue;
            };
            if !super::super::types::ty_matches_impl_self(base, &imp.self_ty, &imp.type_params) {
                continue;
            }
            if let Some(msig) = self.trait_method_lookup(tid, method) {
                return Some((tid, msig));
            }
        }
        None
    }

    /// Trait method lookup including supertraits (returns the signature).
    pub(super) fn trait_method_lookup(&self, tid: TraitId, method: &str) -> Option<TraitMethodSig> {
        let tdef = &self.prog.traits[tid];
        if let Some(m) = tdef.methods.iter().find(|m| m.name == method) {
            return Some(m.clone());
        }
        for (sid, _) in &tdef.supertraits {
            if let Some(m) = self.trait_method_lookup(*sid, method) {
                return Some(m);
            }
        }
        None
    }
}

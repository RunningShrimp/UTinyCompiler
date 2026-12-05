use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    /// Resolves a trait method for a concrete type, returning (fn index, front-end self type).
    pub(super) fn trait_method_fn_sig(
        &mut self,
        tid: TraitId,
        method: &str,
        self_ty: &Ty,
    ) -> (usize, Ty) {
        let base = match self_ty {
            Ty::Ref { inner, .. } | Ty::Box(inner) => (**inner).clone(),
            other => other.clone(),
        };
        if let Some(imp) = self.prog.find_trait_impl(&base, tid) {
            if let Some(&fid) = imp.methods.get(method) {
                let args = infer_impl_args(self.prog, imp, &base);
                let idx = self.cx.fn_index_for(self.prog, fid, &args);
                let fdef = &self.prog.fns[fid];
                let st = fdef
                    .param_tys
                    .first()
                    .map(|t| {
                        let mut subst = super::super::types::make_subst(&fdef.type_params, &args);
                        subst.insert("Self".to_owned(), base.clone());
                        t.subst(&subst).resolve_defaults().strip_lifetimes()
                    })
                    .unwrap_or(Ty::Error);
                return (idx, st);
            }
        }
        // Default body: self is (a reference to) the concrete type.
        let tdef_msig = {
            let mut map: BTreeMap<String, TraitMethodSig> = BTreeMap::new();
            collect_trait_methods_pub(self.prog, tid, &mut map);
            map.get(method).cloned()
        };
        let idx = self.trait_method_fn_for(tid, method, &base);
        let st = match tdef_msig {
            Some(m) if m.self_by_value => base.clone(),
            Some(m) => Ty::Ref {
                mutable: m.self_mut,
                lifetime: None,
                inner: Box::new(base.clone()),
            },
            None => Ty::Ref {
                mutable: false,
                lifetime: None,
                inner: Box::new(base.clone()),
            },
        };
        (idx, st)
    }

    pub(super) fn lower_dyn_call(
        &mut self,
        trait_id: TraitId,
        method: &str,
        receiver: &Expr,
        args: &[Expr],
        span: &SourceSpan,
    ) {
        // Receiver -> interface value.
        let rt = self.expr_ty(receiver);
        match &rt {
            Ty::Ref { inner, .. } if peels_to_dyn(inner) => {
                // &dyn Trait / &Box<dyn>: load the receiver value out of its cell,
                // then peel thin-pointer layers until we hold the interface value.
                self.lower_place_ptr(receiver);
                let iface_ty = self.ty_id(&Ty::DynTrait {
                    trait_id,
                    args: Vec::new(),
                });
                let mut front = rt.clone();
                let mut v = self.ty_id(&front);
                let cell_ptr = self.cx.table.intern(TypeKind::Pointer {
                    target: v,
                    qualifiers: Default::default(),
                    allow_arithmetic: false,
                });
                self.emit(Inst::LoadPtrAt {
                    ptr_ty: cell_ptr,
                    volatile: false,
                    atomic: false,
                    source: dummy_span(),
                });
                while v != iface_ty {
                    self.emit(Inst::LoadPtrAt {
                        ptr_ty: v,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    });
                    front = match front {
                        Ty::Ref { inner, .. } | Ty::Box(inner) => (*inner).clone(),
                        _ => break,
                    };
                    v = self.ty_id(&front);
                }
            }
            Ty::Box(inner)
                if matches!(inner.as_ref(), Ty::DynTrait { .. }) && is_place_expr(receiver) =>
            {
                // Box<dyn> value IS the interface payload carrier.
                self.lower_place_ptr(receiver);
                let iface_ty = self.ty_id(inner);
                let ptr_ty = self.cx.table.intern(TypeKind::Pointer {
                    target: iface_ty,
                    qualifiers: Default::default(),
                    allow_arithmetic: false,
                });
                self.emit(Inst::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: dummy_span(),
                });
            }
            _ => {
                self.lower_expr(receiver);
            }
        }
        for a in args {
            self.lower_expr(a);
        }
        let iface_ty = self.ty_id(&Ty::DynTrait {
            trait_id,
            args: Vec::new(),
        });
        let method_idx = self
            .cx
            .table
            .get(self.cx.table.unwrap_named(iface_ty))
            .and_then(|k| match k {
                TypeKind::Interface { methods, .. } => {
                    methods.iter().position(|m| m.name == method)
                }
                _ => None,
            })
            .unwrap_or(0);
        self.emit(Inst::CallInterfaceAt {
            iface_ty,
            method_idx,
            source: span.clone(),
        });
    }
}

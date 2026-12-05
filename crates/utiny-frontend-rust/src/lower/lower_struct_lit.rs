use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Struct literals & calls
    // ------------------------------------------------------------------

    pub(super) fn lower_struct_lit(
        &mut self,
        _path: &[String],
        fields: &[(String, Expr, SourceSpan)],
        base: Option<&Expr>,
        ty: &Ty,
    ) {
        match ty {
            Ty::Enum { id, args } => {
                // Struct-variant literal.
                let edef = &self.prog.enums[*id];
                let subst = super::super::types::make_subst(&edef.type_params, args);
                let vi = fields
                    .first()
                    .and_then(|(fname, _, _)| {
                        edef.variants
                            .iter()
                            .position(|v| v.is_struct && v.fields.iter().any(|(n, _)| n == fname))
                    })
                    .unwrap_or(0);
                let vdef = &edef.variants[vi];
                let ordered = self.order_variant_fields(vdef, fields, &subst);
                for (_, e) in &ordered {
                    self.lower_expr(e);
                    self.apply_coercion(&e.span);
                }
                let id = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: id,
                    variant_idx: vi,
                });
            }
            Ty::Struct { id, args } => {
                let sdef = &self.prog.structs[*id];
                let subst = super::super::types::make_subst(&sdef.type_params, args);
                let struct_ty = self.ty_id(ty);
                if sdef.fields.is_empty() {
                    self.emit(Inst::MakeStruct { ty: struct_ty });
                    return;
                }
                if let Some(b) = base {
                    // Functional update: load base, then set fields.
                    self.lower_expr(b);
                    let tmp = self.new_cell_slot(ty);
                    self.alloc_cell(tmp);
                    self.store_slot(tmp);
                    for (fname, fexpr, _) in fields {
                        if let Some((fi, fdef)) = sdef
                            .fields
                            .iter()
                            .enumerate()
                            .find(|(_, f)| f.name == *fname)
                        {
                            let _ = fdef.ty.subst(&subst);
                            self.load_slot(tmp);
                            self.lower_expr(fexpr);
                            self.emit(Inst::SetField {
                                ty: struct_ty,
                                field_idx: fi,
                            });
                            self.store_slot(tmp);
                        }
                    }
                    self.load_slot(tmp);
                    return;
                }
                for (fi, _) in sdef.fields.iter().enumerate() {
                    if let Some((_, fexpr, _)) =
                        fields.iter().find(|(n, _, _)| *n == sdef.fields[fi].name)
                    {
                        self.lower_expr(fexpr);
                        self.apply_coercion(&fexpr.span);
                    }
                }
                self.emit(Inst::MakeStruct { ty: struct_ty });
            }
            _ => {}
        }
    }

    #[allow(clippy::type_complexity)]
    fn order_variant_fields<'b>(
        &self,
        vdef: &super::super::types::EnumVariantInfo,
        fields: &'b [(String, Expr, SourceSpan)],
        _subst: &BTreeMap<String, Ty>,
    ) -> Vec<(usize, &'b Expr)> {
        let mut out = Vec::new();
        for (fi, (name, _)) in vdef.fields.iter().enumerate() {
            if let Some((_, e, _)) = fields.iter().find(|(n, _, _)| n == name) {
                out.push((fi, e));
            }
        }
        out
    }

    pub(super) fn lower_call(&mut self, callee: &Expr, args: &[Expr], span: &SourceSpan, ty: &Ty) {
        match self.call_target(span) {
            Some(Callee::Fn { id, args: targs }) => {
                let fidx = self.cx.fn_index_for(self.prog, id, &targs);
                for a in args {
                    self.lower_expr(a);
                    self.apply_coercion(&a.span);
                    self.mark_moved(a);
                }
                self.emit(Inst::CallDirect { function: fidx });
            }
            Some(Callee::VariantCtor { variant_idx, .. }) => {
                for a in args {
                    self.lower_expr(a);
                    self.apply_coercion(&a.span);
                }
                let id = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: id,
                    variant_idx,
                });
            }
            Some(Callee::StructCtor { .. }) => {
                for a in args {
                    self.lower_expr(a);
                    self.apply_coercion(&a.span);
                }
                let id = self.ty_id(ty);
                self.emit(Inst::MakeStruct { ty: id });
            }
            Some(Callee::Builtin(b)) => {
                self.lower_builtin_call(&b, None, args, span, ty);
            }
            Some(Callee::Closure { ty: cty }) => {
                self.lower_expr(callee);
                for a in args {
                    self.lower_expr(a);
                }
                let fty = self.ty_id(&cty);
                self.emit(Inst::CallIndirectAt {
                    func_ty: fty,
                    source: span.clone(),
                });
            }
            _ => {
                for a in args {
                    self.lower_expr(a);
                }
                self.emit_zero_value(ty);
            }
        }
    }

    // ------------------------------------------------------------------
    // Method calls & the builtin method family
    // ------------------------------------------------------------------

    pub(super) fn lower_method_call(
        &mut self,
        receiver: &Expr,
        _method: &str,
        args: &[Expr],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        match self.call_target(span) {
            Some(Callee::Fn { id, args: targs }) => {
                self.lower_fn_method_call(id, &targs, receiver, args, span);
            }
            Some(Callee::TraitMethod {
                trait_id,
                method,
                recv,
            }) => {
                let concrete = recv.subst(&self.subst).resolve_defaults().strip_lifetimes();
                let (fidx, self_ty) = self.trait_method_fn_sig(trait_id, &method, &concrete);
                self.lower_fn_method_call_typed(fidx, &self_ty, receiver, args);
            }
            Some(Callee::DynDispatch { trait_id, method }) => {
                self.lower_dyn_call(trait_id, &method, receiver, args, span);
            }
            Some(Callee::Builtin(b)) => {
                self.lower_builtin_call(&b, Some(receiver), args, span, ty);
            }
            _ => {
                self.lower_expr(receiver);
                for a in args {
                    self.lower_expr(a);
                }
                self.emit_zero_value(ty);
            }
        }
    }

    fn lower_fn_method_call(
        &mut self,
        id: FnId,
        targs: &[Ty],
        receiver: &Expr,
        args: &[Expr],
        _span: &SourceSpan,
    ) {
        let fidx = self.cx.fn_index_for(self.prog, id, targs);
        let fdef = &self.prog.fns[id];
        let self_ty = fdef
            .param_tys
            .first()
            .map(|t| {
                let mut subst = super::super::types::make_subst(&fdef.type_params, targs);
                if let Some(st) = &fdef.owner_self_ty {
                    subst.insert("Self".to_owned(), st.clone());
                }
                t.subst(&subst).resolve_defaults().strip_lifetimes()
            })
            .unwrap_or(Ty::Error);
        self.lower_fn_method_call_typed(fidx, &self_ty, receiver, args);
    }

    fn lower_fn_method_call_typed(
        &mut self,
        fidx: usize,
        self_ty: &Ty,
        receiver: &Expr,
        args: &[Expr],
    ) {
        let recv_ty = self.expr_ty(receiver);
        match self_ty {
            Ty::Ref { inner, .. } => {
                // Callee wants a pointer.
                let want_inner = inner.as_ref().clone();
                let recv_matches_ref = matches!(&recv_ty, Ty::Ref { .. } | Ty::Box(_))
                    && peel_ty(&recv_ty).strip_lifetimes() == want_inner.strip_lifetimes();
                if recv_matches_ref || matches!(want_inner, Ty::Str) {
                    self.lower_expr(receiver);
                } else if matches!(want_inner, Ty::Slice(_)) && matches!(recv_ty, Ty::Vec(_)) {
                    // `&mut [T]` / `&[T]` parameter: load the slice value (Vec *is* a slice).
                    self.lower_expr(receiver);
                } else {
                    self.lower_place_ptr(receiver);
                    self.apply_coercion(&receiver.span);
                }
            }
            _ => {
                // By-value receiver.
                self.lower_expr(receiver);
                self.mark_moved(receiver);
            }
        }
        for a in args {
            self.lower_expr(a);
            self.apply_coercion(&a.span);
            self.mark_moved(a);
        }
        self.emit(Inst::CallDirect { function: fidx });
    }
}

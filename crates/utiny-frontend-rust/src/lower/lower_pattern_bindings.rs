use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    /// Emits bindings for a matched pattern (scrutinee in `scrut_slot`).
    pub(super) fn lower_pattern_bindings(
        &mut self,
        pat: &Pattern,
        scrut_slot: usize,
        scrut_ty: &Ty,
    ) {
        match &pat.kind {
            PatternKind::Binding { name, subpat, .. } => {
                if name != "_" {
                    let bind_ty = self
                        .prog
                        .bind_types
                        .get(&span_key_pub(&pat.span))
                        .cloned()
                        .unwrap_or_else(|| scrut_ty.clone())
                        .subst(&self.subst)
                        .resolve_defaults()
                        .strip_lifetimes();
                    let slot = self.declare_local(name, &bind_ty);
                    // Match ergonomics: a reference binding created BY ergonomics
                    // (`match &e { Pat(x) => }` giving `x: &Payload`) takes the payload
                    // cell's address. A binding whose type EQUALS the payload type
                    // (the payload itself is a reference) binds by value instead.
                    let bind_is_payload = bind_ty.strip_lifetimes() == scrut_ty.strip_lifetimes();
                    let ergonomics_ref = matches!(&bind_ty, Ty::Ref { inner, .. }
                        if !bind_is_payload
                            && inner.strip_lifetimes() == scrut_ty.strip_lifetimes()
                            && !matches!(inner.as_ref(), Ty::Str | Ty::Slice(_) | Ty::Vec(_)));
                    if ergonomics_ref {
                        self.addr_of(scrut_slot);
                        self.store_slot(slot);
                    } else {
                        self.load_scrut(scrut_slot, scrut_ty);
                        self.store_slot(slot);
                    }
                    self.register_drop_for(slot, &bind_ty);
                }
                if let Some(sub) = subpat {
                    self.lower_pattern_bindings(sub, scrut_slot, scrut_ty);
                }
            }
            PatternKind::Ref { inner, .. } => {
                self.lower_pattern_bindings(inner, scrut_slot, scrut_ty);
            }
            PatternKind::Or(alts) => {
                if let Some(first) = alts.first() {
                    self.lower_pattern_bindings(first, scrut_slot, scrut_ty);
                }
            }
            PatternKind::Tuple(pats) => {
                let elem_tys = match peel_ty(scrut_ty) {
                    Ty::Tuple(ts) => ts,
                    _ => vec![Ty::Infer; pats.len()],
                };
                let tuple_ty = self.ty_id(&peel_ty(scrut_ty));
                for (i, sp) in pats.iter().enumerate() {
                    let ety = elem_tys.get(i).cloned().unwrap_or(Ty::Infer);
                    let elem_slot = self.new_cell_slot(&ety);
                    self.alloc_cell(elem_slot);
                    self.load_scrut(scrut_slot, scrut_ty);
                    self.emit(Inst::ProjectField {
                        ty: tuple_ty,
                        field_idx: i,
                    });
                    self.store_slot(elem_slot);
                    self.lower_pattern_bindings(sp, elem_slot, &ety);
                }
            }
            PatternKind::TupleStruct { path, fields } => {
                self.ctor_pattern_bindings(path, fields, scrut_slot, scrut_ty);
            }
            PatternKind::Struct { path, fields, .. } => {
                let names: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
                let pats: Vec<Pattern> = fields.iter().map(|f| f.pat.clone()).collect();
                self.struct_pattern_bindings(path, &names, &pats, scrut_slot, scrut_ty);
            }
            _ => {}
        }
    }

    /// Evaluates a receiver and leaves a SLICE value, dereferencing `&Vec`/`&&[T]`.
    pub(super) fn lower_slice_value(&mut self, recv: &Expr, recv_ty: &Ty) {
        self.lower_expr(recv);
        let mut cur = recv_ty.clone();
        while let Ty::Ref { inner, .. } = cur {
            match inner.as_ref() {
                // `&Vec<T>` is a pointer to the slice cell: load the slice out.
                Ty::Vec(_) => {
                    let ptr_ty = self.ptr_ty_id(inner.as_ref());
                    self.emit(Inst::LoadPtrAt {
                        ptr_ty,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    });
                    break;
                }
                // `&[T]`'s value IS the slice already; no deref.
                Ty::Slice(_) => break,
                _ => cur = inner.as_ref().clone(),
            }
        }
    }

    /// Evaluates an expression and stores the result into a fresh cell, returning the slot.
    /// Used for operands that are followed by further (possibly branchy) evaluation, so
    /// no intermediate value ever rides the operand stack across a block boundary.
    pub(super) fn eval_stash(&mut self, expr: &Expr) -> usize {
        let ty = self.expr_ty(expr);
        if matches!(ty, Ty::Unit | Ty::Never) {
            self.lower_expr(expr);
            return usize::MAX;
        }
        let slot = self.new_cell_slot(&ty);
        self.alloc_cell(slot);
        self.lower_expr(expr);
        self.apply_coercion(&expr.span);
        self.store_slot(slot);
        slot
    }

    /// Loads a stashed operand (or does nothing for unit expressions).
    pub(super) fn load_stash(&mut self, slot: usize) {
        if slot != usize::MAX {
            self.load_slot(slot);
        }
    }

    /// Loads the scrutinee VALUE, dereferencing through a reference scrutinee type.
    pub(super) fn load_scrut(&mut self, scrut_slot: usize, scrut_ty: &Ty) {
        self.load_slot(scrut_slot);
        if let Ty::Ref { inner, .. } = scrut_ty {
            if !matches!(inner.as_ref(), Ty::Str | Ty::Slice(_) | Ty::Vec(_)) {
                let ptr_ty = self.ptr_ty_id(inner);
                self.emit(Inst::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: dummy_span(),
                });
            }
        }
    }

    fn ctor_pattern_bindings(
        &mut self,
        path: &[String],
        fields: &[Pattern],
        scrut_slot: usize,
        scrut_ty: &Ty,
    ) {
        let last = path.last().map(String::as_str).unwrap_or("");
        let peeled = peel_ty(scrut_ty);
        let e = self.ty_id(&peeled);
        match &peeled {
            Ty::Option(inner) if last == "Some" => {
                let payload_slot = self.new_cell_slot(inner);
                self.alloc_cell(payload_slot);
                self.load_scrut(scrut_slot, scrut_ty);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 0,
                    field_idx: 0,
                    source: dummy_span(),
                });
                self.store_slot(payload_slot);
                if let Some(f) = fields.first() {
                    self.lower_pattern_bindings(f, payload_slot, inner);
                }
            }
            Ty::Result(ok, err) if last == "Ok" || last == "Err" => {
                let (vi, inner) = if last == "Ok" { (0, ok) } else { (1, err) };
                let payload_slot = self.new_cell_slot(inner);
                self.alloc_cell(payload_slot);
                self.load_scrut(scrut_slot, scrut_ty);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: vi,
                    field_idx: 0,
                    source: dummy_span(),
                });
                self.store_slot(payload_slot);
                if let Some(f) = fields.first() {
                    self.lower_pattern_bindings(f, payload_slot, inner);
                }
            }
            Ty::Enum { id, args } => {
                let edef = &self.prog.enums[*id];
                let subst = super::super::types::make_subst(&edef.type_params, args);
                if let Some((vi, vdef)) = edef
                    .variants
                    .iter()
                    .enumerate()
                    .find(|(_, v)| v.name == last)
                {
                    for (fi, fp) in fields.iter().enumerate() {
                        let fty = vdef
                            .fields
                            .get(fi)
                            .map(|(_, t)| t.subst(&subst))
                            .unwrap_or(Ty::Infer);
                        let payload_slot = self.new_cell_slot(&fty);
                        self.alloc_cell(payload_slot);
                        self.load_scrut(scrut_slot, scrut_ty);
                        self.emit(Inst::TaggedEnumPayloadAt {
                            ty: e,
                            variant_idx: vi,
                            field_idx: fi,
                            source: dummy_span(),
                        });
                        self.store_slot(payload_slot);
                        self.lower_pattern_bindings(fp, payload_slot, &fty);
                    }
                }
            }
            Ty::Struct { id, args } => {
                let sdef = &self.prog.structs[*id];
                let subst = super::super::types::make_subst(&sdef.type_params, args);
                let struct_ty = self.ty_id(&peeled);
                for (fi, fp) in fields.iter().enumerate() {
                    let fty = sdef
                        .fields
                        .get(fi)
                        .map(|f| f.ty.subst(&subst))
                        .unwrap_or(Ty::Infer);
                    let payload_slot = self.new_cell_slot(&fty);
                    self.alloc_cell(payload_slot);
                    self.load_scrut(scrut_slot, scrut_ty);
                    self.emit(Inst::ProjectField {
                        ty: struct_ty,
                        field_idx: fi,
                    });
                    self.store_slot(payload_slot);
                    self.lower_pattern_bindings(fp, payload_slot, &fty);
                }
            }
            _ => {}
        }
    }
}

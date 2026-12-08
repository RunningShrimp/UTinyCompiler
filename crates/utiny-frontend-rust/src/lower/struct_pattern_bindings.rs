use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    pub(super) fn struct_pattern_bindings(
        &mut self,
        path: &[String],
        names: &[String],
        pats: &[Pattern],
        scrut_slot: usize,
        scrut_ty: &Ty,
    ) {
        let last = path.last().map(String::as_str).unwrap_or("");
        let peeled = peel_ty(scrut_ty);
        let e = self.ty_id(&peeled);
        match &peeled {
            Ty::Enum { id, args } => {
                let edef = &self.prog.enums[*id];
                let subst = super::super::types::make_subst(&edef.type_params, args);
                if let Some((vi, vdef)) = edef
                    .variants
                    .iter()
                    .enumerate()
                    .find(|(_, v)| v.name == last)
                {
                    for (name, fp) in names.iter().zip(pats) {
                        if let Some((fi, (_, fty))) =
                            vdef.fields.iter().enumerate().find(|(_, (n, _))| n == name)
                        {
                            let fty = fty.subst(&subst);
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
            }
            Ty::Struct { id, args } => {
                let sdef = &self.prog.structs[*id];
                let subst = super::super::types::make_subst(&sdef.type_params, args);
                let struct_ty = self.ty_id(&peeled);
                for (name, fp) in names.iter().zip(pats) {
                    if let Some((fi, fdef)) = sdef
                        .fields
                        .iter()
                        .enumerate()
                        .find(|(_, f)| f.name == *name)
                    {
                        let fty = fdef.ty.subst(&subst);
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
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------------
    // Closures
    // ------------------------------------------------------------------

    pub(super) fn lower_closure_value(&mut self, expr: &Expr, clo_ty: &Ty) {
        let key = span_key_pub(&expr.span);
        if let Some(&(fidx, _)) = self.cx.closure_fns.get(&key) {
            // Already synthesized (shouldn't happen for fresh spans).
            let _ = fidx;
        }
        // Compute captures: free names intersecting current scopes.
        let mut captured: BTreeMap<String, (usize, Ty)> = BTreeMap::new();
        if let ExprKind::Closure { body, is_move, .. } = &expr.kind {
            let mut free = BTreeSet::new();
            let bound = self.all_bound_names();
            super::super::borrowck::collect_free_paths_pub(body, &bound, &mut free);
            let mut idx = 0;
            for name in &free {
                if let Some(slot) = self.slot_of(name) {
                    let fty = self.slot_front_tys[slot].clone();
                    if *is_move || !self.prog.needs_drop(&fty) {
                        // Capture by value: copy into a fresh heap cell.
                        captured.insert(name.clone(), (idx, fty));
                        idx += 1;
                    } else {
                        captured.insert(name.clone(), (idx, fty));
                        idx += 1;
                    }
                }
            }
            self.synthesize_closure(expr, clo_ty, &captured, *is_move, body);
        }
    }

    fn all_bound_names(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for s in self.scopes.iter_scopes_rev().rev() {
            out.extend(s.keys().cloned());
        }
        out
    }

    fn synthesize_closure(
        &mut self,
        expr: &Expr,
        clo_ty: &Ty,
        captured: &BTreeMap<String, (usize, Ty)>,
        is_move: bool,
        _body: &Expr,
    ) {
        let key = span_key_pub(&expr.span);
        // Env struct: one pointer field per capture.
        let mut field_tys: Vec<TypeId> = Vec::new();
        let mut capture_slots: Vec<(String, usize, Ty)> = Vec::new();
        for (name, (fi, fty)) in captured {
            let src_slot = self.slot_of(name).expect("capture slot");
            capture_slots.push((name.clone(), *fi, fty.clone()));
            let _ = src_slot;
            field_tys.push(self.ptr_ty_id(fty));
        }
        let env_struct_ty = self.cx.make_struct_type(
            &format!("__cloenv_{}_{}", expr.span.start, expr.span.end),
            &field_tys,
        );
        let env_ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: env_struct_ty,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        // Allocate env + store captured cell pointers.
        let env_slot = self.new_raw_slot(env_ptr_ty);
        self.emit(Inst::HeapAllocAt {
            ptr_ty: env_ptr_ty,
            count_on_stack: false,
            source: expr.span.clone(),
        });
        self.emit(Inst::StoreLocal(env_slot));
        let mut env_field_vals: Vec<usize> = Vec::new();
        for (name, _fi, fty) in &capture_slots {
            let src = self.slot_of(name).expect("capture slot");
            if is_move {
                // Move: copy the value into a fresh heap cell, capture that pointer.
                let cell_ptr_ty = self.ptr_ty_id(fty);
                let tmp = self.new_raw_slot(cell_ptr_ty);
                self.emit(Inst::HeapAllocAt {
                    ptr_ty: cell_ptr_ty,
                    count_on_stack: false,
                    source: expr.span.clone(),
                });
                self.emit(Inst::StoreLocal(tmp));
                self.emit(Inst::LoadLocal(tmp));
                self.load_slot(src);
                self.emit(Inst::StorePtrAt {
                    ptr_ty: cell_ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: expr.span.clone(),
                });
                self.mark_moved(&Expr {
                    kind: ExprKind::Path {
                        segments: vec![super::super::ast::PathSegment {
                            name: name.clone(),
                            args: Vec::new(),
                            span: expr.span.clone(),
                        }],
                    },
                    span: expr.span.clone(),
                    origin: None,
                });
                env_field_vals.push(tmp);
            } else {
                // By reference: capture the local's own cell pointer.
                env_field_vals.push(src);
            }
        }
        for (i, src) in env_field_vals.iter().enumerate() {
            let is_ptr_slot = !is_move;
            if is_ptr_slot {
                self.addr_of(*src);
            } else {
                self.emit(Inst::LoadLocal(*src));
            }
            let _ = i;
        }
        self.emit(Inst::MakeStruct { ty: env_struct_ty });
        let env_val_tmp = self.new_raw_slot(env_struct_ty);
        self.emit(Inst::StoreLocal(env_val_tmp));
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::LoadLocal(env_val_tmp));
        self.emit(Inst::StorePtrAt {
            ptr_ty: env_ptr_ty,
            volatile: false,
            atomic: false,
            source: expr.span.clone(),
        });
        // Synthesize the closure function.
        let fidx = self
            .cx
            .alloc_fn(format!("__closure_{}_{}", expr.span.start, expr.span.end));
        self.cx.closure_fns.insert(key, (fidx, clo_ty.clone()));
        // Lower the closure body in a sub-context (deferred to avoid nested &mut borrows:
        // we reuse `self` after this call returns via the pending queue).
        let captures_for_spec: Vec<(String, usize, Ty)> = capture_slots
            .iter()
            .map(|(n, fi, t)| (n.clone(), *fi, t.clone()))
            .collect();
        self.cx.pending_synth.push(SynthSpec::Closure {
            idx: fidx,
            expr: expr.clone(),
            closure_ty: clo_ty.clone(),
            module: self.fdef.module.clone(),
        });
        self.cx.closure_specs.insert(
            fidx,
            ClosureSpec {
                captures: captures_for_spec,
                env_struct_ty,
                env_ptr_ty,
            },
        );
        // Value = closure { function, env }.
        let func_ty = self.ty_id(clo_ty);
        self.emit(Inst::LoadLocal(env_slot));
        self.emit(Inst::MakeClosure {
            func_ty,
            function: fidx,
            env_ptr_ty: Some(env_ptr_ty),
        });
    }
}

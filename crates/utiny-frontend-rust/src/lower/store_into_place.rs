use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    /// Stores the value on the stack into a place expression.
    pub(super) fn store_into_place(&mut self, lhs: &Expr) {
        let lt = self.expr_ty(lhs);
        match &lhs.kind {
            ExprKind::Path { segments } if segments.len() == 1 => {
                if let Some(slot) = self.slot_of(&segments[0].name) {
                    self.store_slot(slot);
                    return;
                }
                self.emit(Inst::Drop);
            }
            ExprKind::Unary {
                op: UnaryOp::Deref,
                expr: inner,
            } => {
                let inner_ty = self.expr_ty(inner);
                let target = match &inner_ty {
                    Ty::Ref { inner, .. } | Ty::Box(inner) | Ty::RefGuard { elem: inner, .. } => {
                        (**inner).clone()
                    }
                    _ => lt.clone(),
                };
                // Stack: [value]; compute the pointer, then StorePtrAt.
                let tmp = self.new_cell_slot(&lt);
                self.alloc_cell(tmp);
                self.store_slot(tmp);
                self.lower_expr(inner);
                self.load_slot(tmp);
                let ptr_ty = self.ptr_ty_id(&target);
                self.emit(Inst::StorePtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: lhs.span.clone(),
                });
            }
            ExprKind::Field { .. } | ExprKind::TupleIndex { .. } => {
                let tmp = self.new_cell_slot(&lt);
                self.alloc_cell(tmp);
                self.store_slot(tmp);
                self.lower_place_ptr(lhs);
                self.load_slot(tmp);
                let ptr_ty = self.ptr_ty_id(&lt);
                self.emit(Inst::StorePtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: lhs.span.clone(),
                });
            }
            _ => {
                self.emit(Inst::Drop);
            }
        }
    }

    /// After assignment/re-init, reset the drop flag of the place's root local to `true`.
    pub(super) fn mark_reinit(&mut self, lhs: &Expr) {
        let mut cur = lhs;
        loop {
            match &cur.kind {
                ExprKind::Path { segments } if segments.len() == 1 => {
                    if let Some(slot) = self.slot_of(&segments[0].name) {
                        if let Some(&flag) = self.flag_slots.get(&slot) {
                            self.const_bool(true);
                            self.store_slot(flag);
                        }
                    }
                    return;
                }
                ExprKind::Field { receiver, .. }
                | ExprKind::TupleIndex { receiver, .. }
                | ExprKind::Index { receiver, .. } => cur = receiver,
                _ => return,
            }
        }
    }

    /// After a by-value move of a local, clear its drop flag.
    pub(super) fn mark_moved(&mut self, expr: &Expr) {
        let ty = self.expr_ty(expr);
        if self.prog.is_copy(&ty) {
            return;
        }
        if let ExprKind::Path { segments } = &expr.kind {
            if segments.len() == 1 {
                if let Some(slot) = self.slot_of(&segments[0].name) {
                    if let Some(&flag) = self.flag_slots.get(&slot) {
                        self.const_bool(false);
                        self.store_slot(flag);
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Casts & coercions
    // ------------------------------------------------------------------

    pub(super) fn emit_cast(&mut self, from: &Ty, to: &Ty) {
        let from_id = self.ty_id(from);
        let to_id = self.ty_id(to);
        if from_id == to_id {
            return;
        }
        let mode = match (
            from.is_numeric() || matches!(from, Ty::Bool | Ty::Char),
            to.is_numeric(),
        ) {
            _ if from.is_float() && to.is_float() => CastMode::FloatToFloat,
            _ if from.is_float() && to.is_int() => CastMode::FloatToIntGo,
            _ if from.is_int() && to.is_float() => CastMode::IntToFloat,
            _ if matches!(from, Ty::Bool) && to.is_int() => CastMode::BoolToInt,
            _ if matches!(from, Ty::Char) && matches!(to, Ty::String | Ty::Str) => {
                CastMode::RuneToString
            }
            _ => CastMode::IntToInt,
        };
        self.emit(Inst::CastAt {
            from: from_id,
            to: to_id,
            mode,
            source: dummy_span(),
        });
    }

    /// Lowers an enum-ctor payload argument; `()` maps to the bool placeholder
    /// used by `ty_id_non_unit` for unit payloads.
    pub(super) fn lower_ctor_payload(&mut self, arg: &Expr) {
        let at = self.expr_ty(arg);
        let at = at.resolve_defaults().strip_lifetimes();
        if matches!(at, Ty::Unit) || matches!(&at, Ty::Tuple(e) if e.is_empty()) {
            self.const_bool(false);
            return;
        }
        self.lower_expr(arg);
        self.apply_coercion(&arg.span);
    }

    /// Applies a recorded coercion at an expression site (deref coercion / dyn unsize).
    pub(super) fn apply_coercion(&mut self, span: &SourceSpan) {
        let Some((source_ty, target)) = self.coercion_of(span) else {
            return;
        };
        // dyn unsizing: value (pointer or box) -> interface.
        let target_inner = match &target {
            Ty::Ref { inner, .. } | Ty::Box(inner) => (**inner).clone(),
            _ => target.clone(),
        };
        if let Ty::DynTrait { trait_id, .. } = &target_inner {
            let itable_idx = self.request_itable_for(*trait_id, &source_ty);
            let iface_ty = self.ty_id(&Ty::DynTrait {
                trait_id: *trait_id,
                args: Vec::new(),
            });
            let concrete_ty = self.ty_id(&source_ty);
            self.emit(Inst::MakeInterface {
                iface_ty,
                concrete_ty,
                itable_idx: Some(itable_idx),
            });
            return;
        }
        // Deref coercion: load through the reference.
        match &source_ty {
            Ty::Ref { inner, .. } => match inner.as_ref() {
                Ty::Str | Ty::Slice(_) | Ty::Vec(_) => {
                    let ptr_ty = self.ptr_ty_id(inner);
                    self.emit(Inst::LoadPtrAt {
                        ptr_ty,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    });
                }
                _ => {
                    let ptr_ty = self.ptr_ty_id(inner);
                    self.emit(Inst::LoadPtrAt {
                        ptr_ty,
                        volatile: false,
                        atomic: false,
                        source: dummy_span(),
                    });
                }
            },
            Ty::Box(inner) => {
                let _ = inner;
                // Box<T> value is already a pointer; for &T coercion it is the same pointer.
            }
            _ => {}
        }
    }

    fn request_itable_for(&mut self, tid: TraitId, source_ty: &Ty) -> usize {
        let concrete = match source_ty {
            Ty::Ref { .. } | Ty::Box(_) => source_ty.clone(),
            other => other.clone(),
        };
        let iface_ty = self.ty_id(&Ty::DynTrait {
            trait_id: tid,
            args: Vec::new(),
        });
        let concrete_ty = self.ty_id(&concrete);
        if let Some(idx) = self
            .cx
            .itables
            .iter()
            .position(|it| it.interface_ty == iface_ty && it.concrete_ty == concrete_ty)
        {
            return idx;
        }
        // Build method function indices.
        let mut map: BTreeMap<String, TraitMethodSig> = BTreeMap::new();
        collect_trait_methods_pub(self.prog, tid, &mut map);
        let methods: Vec<TraitMethodSig> = map.into_values().collect();
        let mut fn_indices = Vec::new();
        for m in &methods {
            let idx = self.trait_method_fn_for(tid, &m.name, &concrete);
            fn_indices.push(idx);
        }
        self.cx.register_itable(iface_ty, concrete_ty, fn_indices)
    }

    pub(super) fn trait_method_fn_for(
        &mut self,
        tid: TraitId,
        method: &str,
        self_ty: &Ty,
    ) -> usize {
        let base = match self_ty {
            Ty::Ref { inner, .. } | Ty::Box(inner) => (**inner).clone(),
            other => other.clone(),
        };
        if let Some(imp) = self.prog.find_trait_impl(&base, tid) {
            if let Some(&fid) = imp.methods.get(method) {
                let args = infer_impl_args(self.prog, imp, &base);
                return self.cx.fn_index_for(self.prog, fid, &args);
            }
        }
        let key = (tid, method.to_owned(), base.clone());
        if let Some(&idx) = self.cx.trait_default_fns.get(&key) {
            return idx;
        }
        let name = format!(
            "__synth_default_{}_{}_{}",
            tid,
            method,
            self.cx.pending_synth.len()
        );
        let idx = self.cx.alloc_fn(name);
        self.cx.trait_default_fns.insert(key, idx);
        self.cx.pending_synth.push(SynthSpec::DefaultMethod {
            idx,
            trait_id: tid,
            method: method.to_owned(),
            self_ty: base,
        });
        idx
    }
}

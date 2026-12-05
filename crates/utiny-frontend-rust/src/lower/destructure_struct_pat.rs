use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    pub(super) fn destructure_struct_pat(
        &mut self,
        path: &[String],
        names: &[String],
        pats: &[Pattern],
        ty: &Ty,
    ) {
        let scrut_slot = self.new_cell_slot(ty);
        self.alloc_cell(scrut_slot);
        self.store_slot(scrut_slot);
        let last = path.last().map(String::as_str).unwrap_or("");
        match ty {
            Ty::Enum { id, args } => {
                let edef = &self.prog.enums[*id];
                let subst = super::super::types::make_subst(&edef.type_params, args);
                if let Some((vi, vdef)) = edef
                    .variants
                    .iter()
                    .enumerate()
                    .find(|(_, v)| v.name == last)
                {
                    let e = self.ty_id(ty);
                    for (name, fp) in names.iter().zip(pats) {
                        if let Some((fi, (_, fty))) =
                            vdef.fields.iter().enumerate().find(|(_, (n, _))| n == name)
                        {
                            let fty = fty.subst(&subst);
                            self.load_slot(scrut_slot);
                            self.emit(Inst::TaggedEnumPayloadAt {
                                ty: e,
                                variant_idx: vi,
                                field_idx: fi,
                                source: dummy_span(),
                            });
                            self.bind_pattern(fp, &fty, None);
                        }
                    }
                }
            }
            Ty::Struct { id, args } => {
                let sdef = &self.prog.structs[*id];
                let subst = super::super::types::make_subst(&sdef.type_params, args);
                let struct_ty = self.ty_id(ty);
                for (name, fp) in names.iter().zip(pats) {
                    if let Some((fi, fdef)) = sdef
                        .fields
                        .iter()
                        .enumerate()
                        .find(|(_, f)| f.name == *name)
                    {
                        let fty = fdef.ty.subst(&subst);
                        self.load_slot(scrut_slot);
                        self.emit(Inst::ProjectField {
                            ty: struct_ty,
                            field_idx: fi,
                        });
                        self.bind_pattern(fp, &fty, None);
                    }
                }
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------------
    // Place computation (lvalues)
    // ------------------------------------------------------------------

    /// Pushes the ADDRESS of a place expression.
    pub(super) fn lower_place_ptr(&mut self, expr: &Expr) {
        match &expr.kind {
            ExprKind::Path { segments } if segments.len() == 1 => {
                let name = &segments[0].name;
                if let Some(&slot) = self.lookup_slot(name) {
                    self.addr_of(slot);
                    return;
                }
                // Const item: materialize into a temp cell.
                let ty = self.expr_ty(expr);
                let slot = self.new_cell_slot(&ty);
                self.alloc_cell(slot);
                self.lower_const_value(&ty, name);
                self.store_slot(slot);
                self.addr_of(slot);
            }
            ExprKind::Field { receiver, field } => {
                self.lower_place_ptr(receiver);
                let rt = self.expr_ty(receiver);
                let (idx, _fty) = self.field_index_of(&rt, field);
                self.adjust_ptr_for_deref(&rt);
                let target_id = self.ty_id(&_fty);
                let out_ptr = self.cx.table.intern(TypeKind::Pointer {
                    target: target_id,
                    qualifiers: Default::default(),
                    allow_arithmetic: false,
                });
                let place_ptr_ty2 = self.ptr_ty_id(&peel_ty(&rt));
                self.emit(Inst::FieldPtr {
                    ptr_ty: place_ptr_ty2,
                    field_idx: idx,
                    out_ptr_ty: out_ptr,
                });
            }
            ExprKind::TupleIndex { receiver, index } => {
                self.lower_place_ptr(receiver);
                let rt = self.expr_ty(receiver);
                let elem = match peel_ty(&rt) {
                    Ty::Tuple(ts) => ts.get(*index).cloned().unwrap_or(Ty::Infer),
                    _ => Ty::Infer,
                };
                let target_id = self.ty_id(&elem);
                let out_ptr = self.cx.table.intern(TypeKind::Pointer {
                    target: target_id,
                    qualifiers: Default::default(),
                    allow_arithmetic: false,
                });
                let place_ptr_ty = self.ptr_ty_id(&peel_ty(&rt));
                self.emit(Inst::FieldPtr {
                    ptr_ty: place_ptr_ty,
                    field_idx: *index,
                    out_ptr_ty: out_ptr,
                });
            }
            ExprKind::Unary {
                op: UnaryOp::Deref,
                expr: inner,
            } => {
                // The address of `*p` is the pointer value itself.
                self.lower_expr(inner);
            }
            _ => {
                // Rvalue place: materialize into a temp cell.
                let ty = self.expr_ty(expr);
                let slot = self.new_cell_slot(&ty);
                self.alloc_cell(slot);
                self.lower_expr(expr);
                self.store_slot(slot);
                self.addr_of(slot);
            }
        }
    }

    /// If `rt` is a reference/box, loads the pointer through to the target.
    pub(super) fn adjust_ptr_for_deref(&mut self, rt: &Ty) {
        match rt {
            Ty::Ref { .. } | Ty::Box(_) => {
                // Stack top is the ADDRESS of the cell holding the reference value;
                // load the reference value (the actual pointer) through the cell type.
                let ptr_ty = self.ptr_ty_id(rt);
                self.emit(Inst::LoadPtrAt {
                    ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: dummy_span(),
                });
            }
            _ => {}
        }
    }

    fn lookup_slot(&self, name: &str) -> Option<&usize> {
        for s in self.scopes.iter().rev() {
            if let Some(slot) = s.get(name) {
                return Some(slot);
            }
        }
        None
    }

    pub(super) fn slot_of(&self, name: &str) -> Option<usize> {
        self.lookup_slot(name).copied()
    }

    pub(super) fn field_index_of(&mut self, rt: &Ty, field: &str) -> (usize, Ty) {
        match peel_ty(rt) {
            Ty::Struct { id, args } => {
                let sdef = &self.prog.structs[id];
                let subst = super::super::types::make_subst(&sdef.type_params, &args);
                if let Some((i, f)) = sdef
                    .fields
                    .iter()
                    .enumerate()
                    .find(|(_, f)| f.name == field)
                {
                    return (i, f.ty.subst(&subst));
                }
                (0, Ty::Error)
            }
            Ty::Tuple(ts) => {
                if let Ok(i) = field.parse::<usize>() {
                    (i, ts.get(i).cloned().unwrap_or(Ty::Error))
                } else {
                    (0, Ty::Error)
                }
            }
            _ => (0, Ty::Error),
        }
    }

    fn lower_const_value(&mut self, ty: &Ty, _name: &str) {
        self.emit_zero_value(ty);
    }
}

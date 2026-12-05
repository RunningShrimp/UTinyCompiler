use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Blocks, statements, patterns
    // ------------------------------------------------------------------

    /// Lowers a block; returns the tail expression type when it yields a value.
    pub(super) fn lower_block(&mut self, block: &Block) -> Option<Ty> {
        self.rec_depth += 1;
        assert!(self.rec_depth <= 50000, "REC lower_block");
        self.push_scope();
        for stmt in &block.stmts {
            self.lower_stmt(stmt);
        }
        let tail_ty = block.tail.as_ref().map(|t| {
            let ty = self.expr_ty(t);
            self.lower_expr(t);
            ty
        });
        self.pop_scope();
        tail_ty
    }

    fn lower_stmt(&mut self, stmt: &Stmt) {
        self.rec_depth += 1;
        assert!(self.rec_depth <= 50000, "REC lower_stmt");
        match &stmt.kind {
            StmtKind::Let {
                pat,
                init,
                else_block,
                ..
            } => {
                if let Some(b) = else_block {
                    // `let PAT = init else { ... }`: test the pattern; on mismatch run the
                    // (diverging) else block.
                    let init_expr = init.as_ref().expect("let-else init");
                    let ty = self.expr_ty(init_expr);
                    let scrut_slot = self.new_cell_slot(&ty);
                    self.alloc_cell(scrut_slot);
                    self.lower_expr(init_expr);
                    self.apply_coercion(&init_expr.span);
                    self.store_slot(scrut_slot);
                    let matched = self.new_block();
                    let not_matched = self.new_block();
                    let end_b = self.new_block();
                    self.lower_pattern_test(pat, scrut_slot, &ty, matched, not_matched);
                    self.set_block(matched);
                    self.push_scope();
                    self.lower_pattern_bindings(pat, scrut_slot, &ty);
                    self.jump(end_b);
                    self.set_block(not_matched);
                    self.push_scope();
                    self.lower_block(b);
                    self.pop_scope();
                    self.jump(end_b);
                    self.set_block(end_b);
                } else if let Some(init) = init {
                    let ty = self.expr_ty(init);
                    let is_unit = matches!(ty, Ty::Unit | Ty::Never);
                    if !is_unit {
                        self.lower_expr(init);
                        self.apply_coercion(&init.span);
                        self.mark_moved(init);
                        self.bind_pattern(pat, &ty, Some(init));
                    } else {
                        self.lower_expr(init);
                        self.bind_pattern_unit(pat);
                    }
                } else {
                    self.bind_pattern_unit(pat);
                }
            }
            StmtKind::Item(_) => {}
            StmtKind::Expr { expr, .. } => {
                let ty = self.expr_ty(expr);
                self.lower_expr(expr);
                if !matches!(ty, Ty::Unit | Ty::Never) {
                    self.mark_moved(expr);
                    self.emit(Inst::Drop);
                }
            }
        }
    }

    fn bind_pattern_unit(&mut self, pat: &Pattern) {
        if let PatternKind::Binding { name, .. } = &pat.kind {
            if name != "_" {
                let slot = self.declare_local(name, &Ty::Bool);
                self.const_bool(false);
                self.store_slot(slot);
            }
        }
    }

    /// Binds a pattern to the value on the stack.
    pub(super) fn bind_pattern(&mut self, pat: &Pattern, ty: &Ty, _init: Option<&Expr>) {
        self.rec_depth += 1;
        assert!(self.rec_depth <= 50000, "REC bind_pattern");
        match &pat.kind {
            PatternKind::Wildcard
            | PatternKind::Rest
            | PatternKind::Lit(_)
            | PatternKind::Range { .. } => {
                self.emit(Inst::Drop);
            }
            PatternKind::Binding { name, .. } => {
                if name == "_" {
                    self.emit(Inst::Drop);
                    return;
                }
                let slot = self.declare_local(name, ty);
                self.store_slot(slot);
                self.register_drop_for(slot, ty);
            }
            PatternKind::Ref { inner, .. } => {
                // `&pat` against a reference value: the value on stack is the reference;
                // bind inner against the pointee by loading.
                let inner_ty = match ty {
                    Ty::Ref { inner, .. } => (**inner).clone(),
                    _ => ty.clone(),
                };
                self.bind_pattern_ref(inner, &inner_ty);
            }
            PatternKind::Or(alts) => {
                // Bindings are identical across alternatives; bind the first.
                if let Some(first) = alts.first() {
                    self.bind_pattern(first, ty, None);
                } else {
                    self.emit(Inst::Drop);
                }
            }
            PatternKind::Tuple(pats) => {
                let elem_tys = match ty {
                    Ty::Tuple(ts) => ts.clone(),
                    _ => vec![Ty::Infer; pats.len()],
                };
                let scrut_slot = self.new_cell_slot(ty);
                self.alloc_cell(scrut_slot);
                self.store_slot(scrut_slot);
                for (i, sp) in pats.iter().enumerate() {
                    let ety = elem_tys.get(i).cloned().unwrap_or(Ty::Infer);
                    self.project_tuple_field(scrut_slot, ty, i, &ety);
                    self.bind_pattern(sp, &ety, None);
                }
            }
            PatternKind::Path(_) | PatternKind::Slice(_) => {
                self.emit(Inst::Drop);
            }
            PatternKind::TupleStruct { path, fields } => {
                self.destructure_ctor(pat, path, fields, ty);
            }
            PatternKind::Struct { path, fields, .. } => {
                let sub_pats: Vec<Pattern> = fields.iter().map(|f| f.pat.clone()).collect();
                let names: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
                self.destructure_struct_pat(path, &names, &sub_pats, ty);
            }
        }
    }

    fn bind_pattern_ref(&mut self, pat: &Pattern, inner_ty: &Ty) {
        // Stack top: reference value. Load the pointee and bind.
        let pointee = self.ty_id(inner_ty);
        let ptr_ty = self.cx.table.intern(TypeKind::Pointer {
            target: pointee,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        });
        self.emit(Inst::LoadPtrAt {
            ptr_ty,
            volatile: false,
            atomic: false,
            source: dummy_span(),
        });
        self.bind_pattern(pat, inner_ty, None);
    }

    /// Pushes field `i` of a tuple-typed cell value.
    fn project_tuple_field(&mut self, cell: usize, tuple_ty: &Ty, idx: usize, _ety: &Ty) {
        let struct_ty = self.ty_id(tuple_ty);
        self.load_slot(cell);
        self.emit(Inst::ProjectField {
            ty: struct_ty,
            field_idx: idx,
        });
    }

    /// Destructures tuple-struct / enum-variant constructor patterns.
    fn destructure_ctor(&mut self, _pat: &Pattern, path: &[String], fields: &[Pattern], ty: &Ty) {
        let scrut_slot = self.new_cell_slot(ty);
        self.alloc_cell(scrut_slot);
        self.store_slot(scrut_slot);
        let last = path.last().map(String::as_str).unwrap_or("");
        match ty {
            Ty::Option(inner) if last == "Some" => {
                let e = self.ty_id(ty);
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: 0,
                    field_idx: 0,
                    source: dummy_span(),
                });
                if let Some(f) = fields.first() {
                    self.bind_pattern(f, inner, None);
                } else {
                    self.emit(Inst::Drop);
                }
            }
            Ty::Result(ok, err) if last == "Ok" || last == "Err" => {
                let (vi, inner) = if last == "Ok" { (0, ok) } else { (1, err) };
                let e = self.ty_id(ty);
                self.load_slot(scrut_slot);
                self.emit(Inst::TaggedEnumPayloadAt {
                    ty: e,
                    variant_idx: vi,
                    field_idx: 0,
                    source: dummy_span(),
                });
                if let Some(f) = fields.first() {
                    self.bind_pattern(f, inner, None);
                } else {
                    self.emit(Inst::Drop);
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
                    let e = self.ty_id(ty);
                    for (fi, fp) in fields.iter().enumerate() {
                        let fty = vdef
                            .fields
                            .get(fi)
                            .map(|(_, t)| t.subst(&subst))
                            .unwrap_or(Ty::Infer);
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
            Ty::Struct { id, args } => {
                let sdef = &self.prog.structs[*id];
                let subst = super::super::types::make_subst(&sdef.type_params, args);
                let struct_ty = self.ty_id(ty);
                for (fi, fp) in fields.iter().enumerate() {
                    let fty = sdef
                        .fields
                        .get(fi)
                        .map(|f| f.ty.subst(&subst))
                        .unwrap_or(Ty::Infer);
                    self.load_slot(scrut_slot);
                    self.emit(Inst::ProjectField {
                        ty: struct_ty,
                        field_idx: fi,
                    });
                    self.bind_pattern(fp, &fty, None);
                }
            }
            _ => {}
        }
    }
}

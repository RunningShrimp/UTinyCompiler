use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    /// Allocates the backing memory cell for a slot (StackAllocAt + StoreLocal).
    pub(super) fn alloc_cell(&mut self, slot: usize) {
        let ptr_ty = self.slot_ptr_tyids[slot];
        let span = dummy_span();
        self.emit(Inst::StackAllocAt {
            ptr_ty,
            count_on_stack: false,
            readonly: false,
            source: span,
        });
        self.emit(Inst::StoreLocal(slot));
    }

    pub(super) fn addr_of(&mut self, slot: usize) {
        self.emit(Inst::LoadLocal(slot));
    }

    /// Pushes the VALUE stored in a slot's memory cell.
    pub(super) fn load_slot(&mut self, slot: usize) {
        let ptr_ty = self.slot_ptr_tyids[slot];
        self.emit(Inst::LoadLocal(slot));
        self.emit(Inst::LoadPtrAt {
            ptr_ty,
            volatile: false,
            atomic: false,
            source: dummy_span(),
        });
    }

    /// Pops a value and stores it into a slot's memory cell.
    /// `StorePtrAt` expects `[ptr, value]` on the stack, so the value is staged
    /// through a scratch local to restore the correct order.
    pub(super) fn store_slot(&mut self, slot: usize) {
        let front = self.slot_front_tys[slot].clone();
        let val_ty = self.ty_id(&front);
        let tmp = self.new_raw_slot(val_ty);
        self.emit(Inst::StoreLocal(tmp));
        self.addr_of(slot);
        self.emit(Inst::LoadLocal(tmp));
        let ptr_ty = self.slot_ptr_tyids[slot];
        self.emit(Inst::StorePtrAt {
            ptr_ty,
            volatile: false,
            atomic: false,
            source: dummy_span(),
        });
    }

    pub(super) fn const_int(&mut self, ty: &Ty, value: i128) {
        let id = self.ty_id(ty);
        self.emit(Inst::ConstInt {
            ty: id,
            bits: value as u64,
        });
    }

    pub(super) fn const_usize(&mut self, value: usize) {
        let id = self.cx.table.u64_id();
        self.emit(Inst::ConstInt {
            ty: id,
            bits: value as u64,
        });
    }

    pub(super) fn const_i64(&mut self, value: i64) {
        let id = self.cx.table.i64_id();
        self.emit(Inst::ConstInt {
            ty: id,
            bits: value as u64,
        });
    }

    pub(super) fn const_bool(&mut self, value: bool) {
        self.emit(Inst::ConstBool(value));
    }

    pub(super) fn const_string(&mut self, s: &str) {
        self.emit(Inst::ConstString(s.as_bytes().to_vec()));
    }

    /// Wraps the current stack-top String in the empty interface (panic payloads).
    pub(super) fn wrap_any(&mut self) {
        let concrete = self.cx.table.string_id();
        self.emit(Inst::MakeInterface {
            iface_ty: self.empty_iface_ty,
            concrete_ty: concrete,
            itable_idx: None,
        });
    }

    pub(super) fn emit_panic_str(&mut self, message: &str, span: &SourceSpan) {
        self.const_string(message);
        self.wrap_any();
        self.emit(Inst::PanicAt {
            any_ty: self.empty_iface_ty,
            source: span.clone(),
        });
    }

    // ------------------------------------------------------------------
    // Entry lowering
    // ------------------------------------------------------------------

    pub fn lower(&mut self) -> FunctionIrV2 {
        let entry = self.new_block();
        self.set_block(entry);
        self.emit(Inst::ScopeEnter);
        // Parameter cell slots (VM params land in slots 0..n; cells are new slots).
        let n_params = self.fdef.param_tys.len();
        let has_env = self.env.is_some();
        let mut param_cells = Vec::new();
        for i in 0..n_params {
            let pty = self.fdef.param_tys[i]
                .subst(&self.subst)
                .resolve_defaults()
                .strip_lifetimes();
            let cell = self.new_cell_slot(&pty);
            self.alloc_cell(cell);
            param_cells.push(cell);
        }
        // Copy VM param values into cells (the env pointer of closures needs no cell).
        for (i, &cell) in param_cells.iter().enumerate() {
            if has_env && i == 0 {
                continue;
            }
            self.emit(Inst::LoadLocal(i));
            self.store_slot(cell);
        }
        // Bind param names.
        for (i, name) in self.fdef.param_names.iter().enumerate() {
            if let Some(top) = self.scopes.last_mut() {
                top.insert(name.clone(), param_cells[i]);
            }
            if has_env && i == 0 {
                continue;
            }
            let pty = self.fdef.param_tys[i]
                .subst(&self.subst)
                .resolve_defaults()
                .strip_lifetimes();
            self.register_drop_for(param_cells[i], &pty);
            if let Some(pat) = self.fdef.ast_params.get(i) {
                if !matches!(
                    pat.kind,
                    PatternKind::Binding { .. } | PatternKind::Wildcard
                ) {
                    self.destructure_param(pat, param_cells[i], &pty);
                }
            }
        }
        // Load captured variables from the closure environment.
        if let Some(env) = self.env.clone() {
            for (name, (fi, fty)) in env.captures {
                let slot = self.new_cell_slot(&fty);
                self.emit(Inst::LoadLocal(0));
                self.emit(Inst::LoadPtrAt {
                    ptr_ty: env.env_ptr_ty,
                    volatile: false,
                    atomic: false,
                    source: dummy_span(),
                });
                self.emit(Inst::ProjectField {
                    ty: env.env_struct_ty,
                    field_idx: fi,
                });
                self.emit(Inst::StoreLocal(slot));
                if let Some(top) = self.scopes.last_mut() {
                    top.insert(name, slot);
                }
            }
        }
        // Return slot for non-unit fns.
        let ret_front = self
            .fdef
            .ret_ty
            .subst(&self.subst)
            .resolve_defaults()
            .strip_lifetimes();
        let ret_slot = if matches!(ret_front, Ty::Unit | Ty::Never) {
            None
        } else {
            let slot = self.new_cell_slot(&ret_front);
            self.alloc_cell(slot);
            // Zero-init for definite initialization.
            self.emit_zero_value(&ret_front);
            self.store_slot(slot);
            Some(slot)
        };
        self.ret_slot = ret_slot;
        self.ret_block = self.new_block();
        // Body.
        let body = self.fdef.body.clone().unwrap_or(Block {
            stmts: Vec::new(),
            tail: None,
            span: dummy_span(),
        });
        let tail_ty = self.lower_block(&body);
        if let Some(t) = tail_ty {
            if !matches!(t, Ty::Unit | Ty::Never) {
                self.store_slot(self.ret_slot.expect("ret slot"));
            }
        }
        self.jump(self.ret_block);
        // Epilogue: load the return value BEFORE releasing the frame's stack scope.
        self.set_block(self.ret_block);
        match (ret_slot, self.ret_slot) {
            (Some(slot), _) => {
                self.load_slot(slot);
                self.emit(Inst::ScopeExit);
                self.term(TerminatorV2::Return { count: 1 });
            }
            _ => {
                self.emit(Inst::ScopeExit);
                self.term(TerminatorV2::Return { count: 0 });
            }
        }
        // Signature.
        let params: Vec<TypeId> = self
            .fdef
            .param_tys
            .iter()
            .enumerate()
            .map(|(i, t)| {
                if i == 0 {
                    if let Some(env) = &self.env {
                        return env.env_ptr_ty;
                    }
                }
                let st = t.subst(&self.subst).resolve_defaults().strip_lifetimes();
                self.ty_id(&st)
            })
            .collect();
        let results: Vec<TypeId> = if ret_slot.is_some() {
            vec![self.ty_id(&ret_front)]
        } else {
            Vec::new()
        };
        FunctionIrV2 {
            name: String::new(),
            params,
            results,
            entry,
            blocks: std::mem::take(&mut self.blocks),
        }
    }

    /// Destructures complex parameter patterns (e.g. `(i, x): (usize, &i32)`) by
    /// loading the parameter cell's value and rebinding it through the pattern.
    fn destructure_param(&mut self, pat: &Pattern, cell: usize, ty: &Ty) {
        if matches!(
            pat.kind,
            PatternKind::Binding { .. } | PatternKind::Wildcard
        ) {
            return;
        }
        self.load_slot(cell);
        self.bind_pattern(pat, ty, None);
    }

    // ------------------------------------------------------------------
    // Scopes & drops
    // ------------------------------------------------------------------

    pub(super) fn push_scope(&mut self) {
        self.scopes.push(BTreeMap::new());
        self.emit(Inst::ScopeEnter);
    }

    pub(super) fn pop_scope(&mut self) {
        self.scopes.pop();
        self.emit(Inst::ScopeExit);
    }

    pub(super) fn declare_local(&mut self, name: &str, ty: &Ty) -> usize {
        let slot = self.new_cell_slot(ty);
        self.alloc_cell(slot);
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name.to_owned(), slot);
        }
        slot
    }
}

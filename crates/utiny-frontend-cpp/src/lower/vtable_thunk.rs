use super::*;

impl<'u> Lowerer<'u> {
    pub(super) fn vtable_thunk(
        &mut self,
        view_class: &str,
        concrete: &str,
        slot_i: usize,
        impl_mangled: &str,
        slot: &super::super::types::VTableSlot,
    ) -> usize {
        if impl_mangled.is_empty() {
            // Pure virtual slot: emit a no-op stub (never called on abstract objects).
            return self.noop_thunk(view_class, concrete, slot_i, slot);
        }
        let name = format!(
            "__vthunk_{}_{}_{}",
            sanitize(concrete),
            sanitize(view_class),
            slot_i
        );
        if let Some(sig) = self.fn_sigs.get(&name) {
            if let Some(idx) = sig.local_idx {
                return idx;
            }
        }
        // Thunk signature: (this: *concrete, slot params...) -> slot ret
        let conc_ptr = self.ptr_ty(&CppType::Class(concrete.to_owned()));
        let mut params = vec![conc_ptr];
        for p in &slot.param_types {
            params.push(self.ty(p));
        }
        let results = if matches!(slot.ret_type, CppType::Void) {
            Vec::new()
        } else {
            vec![self.ty(&slot.ret_type)]
        };
        let idx = self.functions.len();
        self.functions.push(FunctionIrV2 {
            name: name.clone(),
            params: params.clone(),
            results: results.clone(),
            entry: 0,
            blocks: Vec::new(),
        });
        self.fn_sigs.insert(
            name.clone(),
            FnSig {
                params: params.clone(),
                results: results.clone(),
                local_idx: Some(idx),
            },
        );
        self.exports.push(ExportFunc {
            symbol: name.clone(),
            local_fn_idx: idx,
            params: params.clone(),
            results: results.clone(),
            is_public: false,
            is_hidden: false,
            source: None,
        });
        // Body: find the defining class of impl_mangled to adjust `this`
        let defining = self
            .unit
            .classes
            .iter()
            .find(|(_, ci)| ci.methods.iter().any(|m| m.mangled == impl_mangled))
            .map(|(n, _)| n.clone())
            .unwrap_or_else(|| concrete.to_owned());
        let mut fb = FnBuilder::new(params.clone(), results.len());
        // this is param 0
        let this_ptr_ty = conc_ptr;
        // Adjust to defining class subobject via FieldPtr path
        fb.emit(InstructionV2::LoadLocal(0));
        if defining != concrete {
            let path = self
                .find_base_field_path(concrete, &defining)
                .unwrap_or_default();
            let mut cur = concrete.to_owned();
            for fidx in path {
                let cur_ir = self.class_ty(&cur);
                let cp = self.table.intern(TypeKind::Pointer {
                    target: cur_ir,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let next_ir = self.class_ty(&defining);
                let out = self.table.intern(TypeKind::Pointer {
                    target: next_ir,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: cp,
                    field_idx: fidx,
                    out_ptr_ty: out,
                });
                cur = defining.clone();
            }
        }
        // Push remaining params
        for (i, _) in slot.param_types.iter().enumerate() {
            fb.emit(InstructionV2::LoadLocal(i + 1));
        }
        let _ = this_ptr_ty;
        match self.call_target(impl_mangled) {
            CallTarget::Direct(f) => fb.emit(InstructionV2::CallDirect { function: f }),
            CallTarget::Extern(f) => fb.emit(InstructionV2::CallExtern { import_idx: f }),
        }
        fb.seal(TerminatorV2::Return {
            count: results.len(),
        });
        self.functions[idx] = FunctionIrV2 {
            name,
            params,
            results,
            entry: 0,
            blocks: fb.blocks,
        };
        idx
    }

    fn noop_thunk(
        &mut self,
        view_class: &str,
        concrete: &str,
        slot_i: usize,
        slot: &super::super::types::VTableSlot,
    ) -> usize {
        let name = format!(
            "__vthunk_{}_{}_{}",
            sanitize(concrete),
            sanitize(view_class),
            slot_i
        );
        if let Some(sig) = self.fn_sigs.get(&name) {
            if let Some(idx) = sig.local_idx {
                return idx;
            }
        }
        let conc_ptr = self.ptr_ty(&CppType::Class(concrete.to_owned()));
        let mut params = vec![conc_ptr];
        for p in &slot.param_types {
            params.push(self.ty(p));
        }
        let results = if matches!(slot.ret_type, CppType::Void) {
            Vec::new()
        } else {
            vec![self.ty(&slot.ret_type)]
        };
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), results.len());
        for r in &results {
            let t = *r;
            fb.emit(InstructionV2::ZeroInit(t));
        }
        fb.seal(TerminatorV2::Return {
            count: results.len(),
        });
        self.functions.push(FunctionIrV2 {
            name: name.clone(),
            params: params.clone(),
            results: results.clone(),
            entry: 0,
            blocks: fb.blocks,
        });
        self.fn_sigs.insert(
            name.clone(),
            FnSig {
                params: params.clone(),
                results: results.clone(),
                local_idx: Some(idx),
            },
        );
        self.exports.push(ExportFunc {
            symbol: name,
            local_fn_idx: idx,
            params,
            results,
            is_public: false,
            is_hidden: false,
            source: None,
        });
        idx
    }

    fn find_base_field_path(&self, derived: &str, base: &str) -> Option<Vec<usize>> {
        let mut path = Vec::new();
        let mut cur = derived.to_owned();
        let mut depth = 0;
        while cur != base && depth < 32 {
            depth += 1;
            let ci = self.unit.classes.get(&cur)?;
            let b = ci.bases.iter().find(|b| {
                self.unit
                    .classes
                    .get(&b.base_class)
                    .is_some_and(|bc| bc.all_ancestors.contains(base))
            })?;
            path.push(b.field_idx);
            cur = b.base_class.clone();
        }
        if cur == base { Some(path) } else { None }
    }

    pub(super) fn emit_scope_exits(&mut self, fb: &mut FnBuilder, n: usize) {
        for _ in 0..n {
            fb.emit(InstructionV2::ScopeExit);
        }
        fb.scope_depth = fb.scope_depth.saturating_sub(n);
    }
}

pub(super) fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

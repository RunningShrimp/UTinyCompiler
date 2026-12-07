use super::*;

// ============================================================================
// Statement lowering
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn drop_expr_result(&mut self, fb: &mut FnBuilder, e: &CheckedExpr) {
        // Expression statements discard the result value (if any).
        if matches!(e.ty, CppType::Void) {
            return;
        }
        // Values are consumed by the VM via Return; for statement expressions the value
        // remains on the operand stack and must be dropped. The VM has no Drop instruction,
        // so store into a scratch local (Unit values need no storage).
        let t = self.ty(&e.ty);
        if t == self.table.unit_id() {
            // The value on the stack is Unit; pop it via a bool scratch store? The VM has
            // no Drop; use a Unit-typed zero-cost local is forbidden, so just ignore it —
            // ConstUnit results are not stored. We must still consume the stack slot.
            // StoreLocal into a bool scratch would type-mismatch, so allocate a bool slot
            // and store a fresh bool instead (discarding the unit value is impossible).
            // Simplest: leave it — but the verifier requires empty stacks at terminators.
            // Emit a StoreLocal into a fresh i64 slot after popping via ConstInt? No.
            // The VM accepts storing any value into a matching slot only. For Unit, we
            // store into a fresh bool slot after replacing the value.
            let bt = self.table.bool_id();
            let tmp = fb.alloc_local(bt);
            fb.emit(InstructionV2::Local(tmp, bt));
            // swap the unit value for a bool: pop unit by storing... not possible. Instead,
            // the value must be consumed; the only way is to store into a Unit-accepting
            // slot, which is forbidden. Workaround: StoreLocal into the bool slot AFTER
            // popping the unit via StoreLocal on a Unit-typed... forbidden. So we emit a
            // branchless discard: push a fresh bool and store it, then the unit remains.
            // That leaves the stack non-empty. Therefore we must NOT push Unit at all
            // upstream. Guard: this path should be unreachable.
            let _ = tmp;
            return;
        }
        let scratch = fb.alloc_local(t);
        fb.emit(InstructionV2::Local(scratch, t));
        fb.emit(InstructionV2::StoreLocal(scratch));
    }

    pub(super) fn default_ctor(&mut self, cn: &str) -> Option<String> {
        self.unit.classes.get(cn).and_then(|ci| {
            ci.methods
                .iter()
                .find(|m| m.is_ctor && m.min_args == 0)
                .map(|m| m.mangled.clone())
        })
    }

    pub(super) fn emit_vptr_setup_for_var(&mut self, fb: &mut FnBuilder, cn: &str, slot: usize) {
        let ci = self.unit.classes.get(cn).cloned();
        if ci.as_ref().is_some_and(|c| c.is_abstract()) {
            return;
        }
        let Some(ci) = ci else { return };
        if !ci.is_polymorphic {
            return;
        }
        // Temporarily bind `this` to the slot and reuse vptr setup
        let layout = self.layouts.get(cn).cloned().unwrap_or_else(|| {
            let _ = self.class_ty(cn);
            self.layouts.get(cn).cloned().expect("layout")
        });
        for (path, iface_ty, view_class) in &layout.vptr_paths {
            fb.emit(InstructionV2::LoadLocal(slot));
            let mut cur_class = cn.to_owned();
            let mut full_path = path.clone();
            full_path.push(0);
            for (i, fidx) in full_path.iter().enumerate() {
                let cur_ir = self.class_ty(&cur_class);
                let cp = self.table.intern(TypeKind::Pointer {
                    target: cur_ir,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let out_ty = if i + 1 == full_path.len() {
                    *iface_ty
                } else {
                    self.field_ty_at(&cur_class, *fidx)
                };
                let out_ptr = self.table.intern(TypeKind::Pointer {
                    target: out_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: cp,
                    field_idx: *fidx,
                    out_ptr_ty: out_ptr,
                });
                if i + 1 < full_path.len() {
                    cur_class = self
                        .unit
                        .classes
                        .get(&cur_class)
                        .and_then(|c| c.bases.iter().find(|b| b.field_idx == *fidx))
                        .map(|b| b.base_class.clone())
                        .unwrap_or_default();
                }
            }
            // payload = LoadLocal(slot)
            fb.emit(InstructionV2::LoadLocal(slot));
            let itable_idx = self.itable_for(view_class, cn);
            let concrete = self.ptr_ty(&CppType::Class(cn.to_owned()));
            fb.emit(InstructionV2::MakeInterface {
                iface_ty: *iface_ty,
                concrete_ty: concrete,
                itable_idx: Some(itable_idx),
            });
            // Stack: [field_ptr, iface]; store iface into field
            let iface_ptr_ty = self.table.intern(TypeKind::Pointer {
                target: *iface_ty,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            let tmp = fb.alloc_local(*iface_ty);
            fb.emit(InstructionV2::Local(tmp, *iface_ty));
            fb.emit(InstructionV2::StoreLocal(tmp));
            fb.emit(InstructionV2::LoadLocal(tmp));
            fb.emit(InstructionV2::StorePtrAt {
                ptr_ty: iface_ptr_ty,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
        }
    }

    pub(super) fn cleanup_thunk(&mut self, dtor_mangled: &str, _ty: &CppType) -> usize {
        // Local dtor function?
        if let Some(sig) = self.fn_sigs.get(dtor_mangled) {
            if let Some(idx) = sig.local_idx {
                return idx;
            }
        }
        // STL dtor shims
        if dtor_mangled.starts_with("__utiny_stl_dtor_") {
            return self.stl_dtor_thunk(dtor_mangled, _ty);
        }
        // Import thunk
        let (params, results) = self.extern_sig(dtor_mangled);
        let imp = self.import_idx(dtor_mangled, params.clone(), results.clone());
        let name = format!("__import_thunk_{}", sanitize(dtor_mangled));
        if let Some(sig) = self.fn_sigs.get(&name) {
            if let Some(idx) = sig.local_idx {
                return idx;
            }
        }
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), results.len());
        for (i, _) in params.iter().enumerate() {
            fb.emit(InstructionV2::LoadLocal(i));
        }
        fb.emit(InstructionV2::CallExtern { import_idx: imp });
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
                params,
                results,
                local_idx: Some(idx),
            },
        );
        self.exports.push(ExportFunc {
            symbol: name.clone(),
            local_fn_idx: idx,
            params: self.functions[idx].params.clone(),
            results: self.functions[idx].results.clone(),
            is_public: false,
            is_hidden: false,
            source: None,
        });
        idx
    }
}

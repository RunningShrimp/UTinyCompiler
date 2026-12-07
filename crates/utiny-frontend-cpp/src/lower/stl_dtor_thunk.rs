use super::*;

// ============================================================================
// Statement lowering
// ============================================================================

impl<'u> Lowerer<'u> {
    pub(super) fn stl_dtor_thunk(&mut self, dtor_mangled: &str, var_ty: &CppType) -> usize {
        // `__utiny_stl_dtor_<mangled>` — for vector<T> the dtor is a no-op (slice backing
        // is arena-managed); unique_ptr frees its pointer; shared_ptr runs refcount logic.
        if let Some(sig) = self.fn_sigs.get(dtor_mangled) {
            if let Some(idx) = sig.local_idx {
                return idx;
            }
        }
        let is_shared = dtor_mangled.contains("shared_ptr");
        let is_unique = dtor_mangled.contains("unique_ptr");
        let unit = self.table.unit_id();
        let i8t = self.table.i8_id();
        let any_ptr = self.table.intern(TypeKind::Pointer {
            target: i8t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        // env param type = address of the variable (pointer to its storage)
        let env_ptr = self.ptr_ty(var_ty);
        let params = vec![env_ptr];
        let idx = self.functions.len();
        let mut fb = FnBuilder::new(params.clone(), 0);
        if is_shared {
            // ctrl = *(env + 8); if ctrl { strong--; if strong == 0 { delete(obj); free(ctrl) } }
            // The shared_ptr struct is { ptr, ctrl }; env: *struct
            // Load ctrl field
            let ctrl_ty = self.shared_ctrl_ty();
            let ctrl_ptr = self.table.intern(TypeKind::Pointer {
                target: ctrl_ty,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            let i64t = self.table.i64_id();
            // env is **shared_ptr_struct; first load the struct address
            // (env is the address of the variable: *struct)
            // env is a pointer to the shared_ptr struct variable itself
            let struct_ptr = env_ptr;
            fb.emit(InstructionV2::LoadLocal(0));
            let sp_slot = fb.alloc_local(struct_ptr);
            fb.emit(InstructionV2::Local(sp_slot, struct_ptr));
            fb.emit(InstructionV2::StoreLocal(sp_slot));
            // ctrl = sp->ctrl
            fb.emit(InstructionV2::LoadLocal(sp_slot));
            fb.emit(InstructionV2::FieldPtr {
                ptr_ty: struct_ptr,
                field_idx: 1,
                out_ptr_ty: self.table.intern(TypeKind::Pointer {
                    target: ctrl_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                }),
            });
            fb.emit(InstructionV2::LoadPtrAt {
                ptr_ty: self.table.intern(TypeKind::Pointer {
                    target: ctrl_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                }),
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
            let ctrl_slot = fb.alloc_local(ctrl_ptr);
            fb.emit(InstructionV2::Local(ctrl_slot, ctrl_ptr));
            fb.emit(InstructionV2::StoreLocal(ctrl_slot));
            // if ctrl == null: return
            let has_bb = fb.new_block();
            let done_bb = fb.new_block();
            fb.emit(InstructionV2::LoadLocal(ctrl_slot));
            fb.emit(InstructionV2::ConstNull(ctrl_ptr));
            let bt = self.table.bool_id();
            let _ = bt;
            fb.emit(InstructionV2::CompareAt {
                ty: ctrl_ptr,
                op: CompareOpV2::Ne,
                source: self.sp(),
            });
            fb.seal(TerminatorV2::Branch {
                if_true: has_bb,
                if_false: done_bb,
            });
            fb.goto(has_bb);
            // strong field (index 0 of ctrl)
            let strong_ptr = self.table.intern(TypeKind::Pointer {
                target: i64t,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            fb.emit(InstructionV2::LoadLocal(ctrl_slot));
            fb.emit(InstructionV2::FieldPtr {
                ptr_ty: ctrl_ptr,
                field_idx: 0,
                out_ptr_ty: strong_ptr,
            });
            let strong_slot = fb.alloc_local(strong_ptr);
            fb.emit(InstructionV2::Local(strong_slot, strong_ptr));
            fb.emit(InstructionV2::StoreLocal(strong_slot));
            // *strong -= 1
            fb.emit(InstructionV2::LoadLocal(strong_slot));
            fb.emit(InstructionV2::LoadPtrAt {
                ptr_ty: strong_ptr,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
            fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
            fb.emit(InstructionV2::IntOpAt {
                ty: i64t,
                op: IntOp::Sub,
                overflow: OverflowMode::Wrapping,
                source: self.sp(),
            });
            let new_count_slot = fb.alloc_local(i64t);
            fb.emit(InstructionV2::Local(new_count_slot, i64t));
            fb.emit(InstructionV2::StoreLocal(new_count_slot));
            fb.emit(InstructionV2::LoadLocal(strong_slot));
            fb.emit(InstructionV2::LoadLocal(new_count_slot));
            fb.emit(InstructionV2::StorePtrAt {
                ptr_ty: strong_ptr,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
            // if count == 0: call dtor(obj), free ctrl
            let zero_bb = fb.new_block();
            fb.emit(InstructionV2::LoadLocal(new_count_slot));
            fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
            fb.emit(InstructionV2::CompareAt {
                ty: i64t,
                op: CompareOpV2::Eq,
                source: self.sp(),
            });
            fb.seal(TerminatorV2::Branch {
                if_true: zero_bb,
                if_false: done_bb,
            });
            fb.goto(zero_bb);
            // obj field (index 1) + dtor field (index 2)
            let obj_slot = fb.alloc_local(any_ptr);
            fb.emit(InstructionV2::Local(obj_slot, any_ptr));
            fb.emit(InstructionV2::LoadLocal(ctrl_slot));
            fb.emit(InstructionV2::FieldPtr {
                ptr_ty: ctrl_ptr,
                field_idx: 1,
                out_ptr_ty: self.table.intern(TypeKind::Pointer {
                    target: any_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                }),
            });
            fb.emit(InstructionV2::LoadPtrAt {
                ptr_ty: self.table.intern(TypeKind::Pointer {
                    target: any_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                }),
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
            fb.emit(InstructionV2::StoreLocal(obj_slot));
            // dtor(obj) via indirect call
            let dtor_fn_ty = self.table.intern(TypeKind::Func {
                params: vec![any_ptr],
                results: vec![],
                is_closure: false,
            });
            let dtor_fn_ptr = self.table.intern(TypeKind::Pointer {
                target: dtor_fn_ty,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: false,
            });
            fb.emit(InstructionV2::LoadLocal(ctrl_slot));
            fb.emit(InstructionV2::FieldPtr {
                ptr_ty: ctrl_ptr,
                field_idx: 2,
                out_ptr_ty: self.table.intern(TypeKind::Pointer {
                    target: dtor_fn_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: false,
                }),
            });
            fb.emit(InstructionV2::LoadPtrAt {
                ptr_ty: dtor_fn_ptr,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
            fb.emit(InstructionV2::LoadLocal(obj_slot));
            fb.emit(InstructionV2::CallIndirectAt {
                func_ty: dtor_fn_ty,
                source: self.sp(),
            });
            // free(ctrl)
            fb.emit(InstructionV2::LoadLocal(ctrl_slot));
            fb.emit(InstructionV2::HeapFreeAt {
                ptr_ty: ctrl_ptr,
                source: self.sp(),
            });
            fb.seal(TerminatorV2::Jump { target: done_bb });
            fb.goto(done_bb);
        } else if is_unique {
            // env is a pointer to the unique_ptr<T> variable (which holds a *T).
            // obj_ptr = the element pointer type (*T); env_ptr = pointer to the var (**T).
            // obj_ptr = the pointee pointer type (*T); env_ptr = pointer to the var (**T).
            let obj_ptr = match var_ty {
                CppType::Class(_) => self.ty(var_ty),
                _ => any_ptr,
            };
            fb.emit(InstructionV2::LoadLocal(0));
            fb.emit(InstructionV2::LoadPtrAt {
                ptr_ty: env_ptr,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
            let p_slot = fb.alloc_local(obj_ptr);
            fb.emit(InstructionV2::Local(p_slot, obj_ptr));
            fb.emit(InstructionV2::StoreLocal(p_slot));
            let has_bb = fb.new_block();
            let done_bb = fb.new_block();
            fb.emit(InstructionV2::LoadLocal(p_slot));
            fb.emit(InstructionV2::ConstNull(obj_ptr));
            fb.emit(InstructionV2::CompareAt {
                ty: obj_ptr,
                op: CompareOpV2::Ne,
                source: self.sp(),
            });
            fb.seal(TerminatorV2::Branch {
                if_true: has_bb,
                if_false: done_bb,
            });
            fb.goto(has_bb);
            // If the pointee is a polymorphic class, dispatch the virtual dtor through
            // the vptr; otherwise call the direct dtor if present.
            let dtor = self.s_dtor_for(var_ty);
            if let Some(dm) = dtor {
                if self.pointee_is_polymorphic(var_ty) {
                    self.emit_virtual_dtor(&mut fb, p_slot, var_ty, &dm);
                } else {
                    fb.emit(InstructionV2::LoadLocal(p_slot));
                    match self.call_target(&dm) {
                        CallTarget::Direct(f) => fb.emit(InstructionV2::CallDirect { function: f }),
                        CallTarget::Extern(f) => {
                            fb.emit(InstructionV2::CallExtern { import_idx: f })
                        }
                    }
                }
            }
            fb.emit(InstructionV2::LoadLocal(p_slot));
            fb.emit(InstructionV2::HeapFreeAt {
                ptr_ty: obj_ptr,
                source: self.sp(),
            });
            fb.seal(TerminatorV2::Jump { target: done_bb });
            fb.goto(done_bb);
        }
        fb.seal(TerminatorV2::Return { count: 0 });
        let results: Vec<TypeId> = Vec::new();
        let _ = unit;
        self.functions.push(FunctionIrV2 {
            name: dtor_mangled.to_owned(),
            params: params.clone(),
            results: results.clone(),
            entry: 0,
            blocks: fb.blocks,
        });
        let sig_params = params;
        self.fn_sigs.insert(
            dtor_mangled.to_owned(),
            FnSig {
                params: sig_params.clone(),
                results,
                local_idx: Some(idx),
            },
        );
        self.exports.push(ExportFunc {
            symbol: dtor_mangled.to_owned(),
            local_fn_idx: idx,
            params: sig_params,
            results: Vec::new(),
            is_public: false,
            is_hidden: false,
            source: None,
        });
        idx
    }
}

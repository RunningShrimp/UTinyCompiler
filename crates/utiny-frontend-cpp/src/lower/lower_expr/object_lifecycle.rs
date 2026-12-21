use super::*;

impl<'u> Lowerer<'u> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn lower_new_obj(
        &mut self,
        fb: &mut FnBuilder,
        elem_ty: &CppType,
        ctor_mangled: &Option<String>,
        args: &[CheckedExpr],
        array_len: &Option<Box<CheckedExpr>>,
        bag: &mut DiagnosticBag,
    ) {
        let et = self.ty(elem_ty);
        let ep = self.table.intern(TypeKind::Pointer {
            target: et,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        if let Some(len) = array_len.as_ref() {
            self.lower_expr(fb, len, bag);
            fb.emit(InstructionV2::HeapAllocAt {
                ptr_ty: ep,
                count_on_stack: true,
                source: self.sp(),
            });
        } else {
            fb.emit(InstructionV2::HeapAllocAt {
                ptr_ty: ep,
                count_on_stack: false,
                source: self.sp(),
            });
        }
        let slot = fb.alloc_local(ep);
        fb.emit(InstructionV2::Local(slot, ep));
        fb.emit(InstructionV2::StoreLocal(slot));
        if let Some(cm) = ctor_mangled.as_deref() {
            fb.emit(InstructionV2::LoadLocal(slot));
            for a in args {
                self.lower_expr(fb, a, bag);
            }
            match self.call_target(cm) {
                CallTarget::Direct(idx) => fb.emit(InstructionV2::CallDirect { function: idx }),
                CallTarget::Extern(idx) => fb.emit(InstructionV2::CallExtern { import_idx: idx }),
            }
        }
        if let CppType::Class(cn) = elem_ty {
            self.emit_vptr_setup_for_var(fb, cn, slot);
        }
        fb.emit(InstructionV2::LoadLocal(slot));
    }

    pub(super) fn lower_delete_obj(
        &mut self,
        fb: &mut FnBuilder,
        expr: &CheckedExpr,
        elem_ty: &CppType,
        dtor_mangled: &Option<String>,
        bag: &mut DiagnosticBag,
    ) {
        self.lower_expr(fb, expr, bag);
        let et = self.ty(elem_ty);
        let ep = self.table.intern(TypeKind::Pointer {
            target: et,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let slot = fb.alloc_local(ep);
        fb.emit(InstructionV2::Local(slot, ep));
        fb.emit(InstructionV2::StoreLocal(slot));
        if let Some(dm) = dtor_mangled.as_deref() {
            fb.emit(InstructionV2::LoadLocal(slot));
            match self.call_target(dm) {
                CallTarget::Direct(idx) => fb.emit(InstructionV2::CallDirect { function: idx }),
                CallTarget::Extern(idx) => fb.emit(InstructionV2::CallExtern { import_idx: idx }),
            }
        }
        fb.emit(InstructionV2::LoadLocal(slot));
        fb.emit(InstructionV2::HeapFreeAt {
            ptr_ty: ep,
            source: self.sp(),
        });
    }

    pub(super) fn lower_make_lambda(
        &mut self,
        fb: &mut FnBuilder,
        lambda_id: usize,
        captures: &[(String, CppType, bool)],
        bag: &mut DiagnosticBag,
    ) {
        // Build env: allocate a struct of captures on the heap
        let lam = self
            .unit
            .lambdas
            .iter()
            .find(|l| l.id == lambda_id)
            .cloned();
        let fn_idx = self.lambda_fn_idx(lambda_id, lam.as_ref());
        if captures.is_empty() {
            let i8t = self.table.i8_id();
            let envp = self.table.intern(TypeKind::Pointer {
                target: i8t,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            fb.emit(InstructionV2::ConstNull(envp));
            let cft = lam
                .as_ref()
                .map(|l| self.lambda_closure_ft(l))
                .unwrap_or_else(|| {
                    self.table.intern(TypeKind::Func {
                        params: vec![],
                        results: vec![],
                        is_closure: true,
                    })
                });
            fb.emit(InstructionV2::MakeClosure {
                func_ty: cft,
                function: fn_idx,
                env_ptr_ty: Some(envp),
            });
        } else {
            // env struct type
            let cap_tys: Vec<TypeId> = captures.iter().map(|(_, t, _)| self.ty(t)).collect();
            let (size, align, offsets) = self.layout_fields(&cap_tys);
            let env_fields: Vec<StructFieldDef> = captures
                .iter()
                .zip(&offsets)
                .map(|((n, t, _), off)| StructFieldDef {
                    name: n.clone(),
                    ty: self.ty(t),
                    byte_offset: *off,
                    bitfield: None,
                    embedded: false,
                })
                .collect();
            let env_nominal = self.nominal(CLASS_PREFIX, &format!("__lambda_env_{lambda_id}"));
            let env_ty = self.table.intern(TypeKind::Struct {
                nominal_id: env_nominal,
                fields: env_fields,
                size,
                align,
                has_flex_array: false,
                flex_member: None,
            });
            let env_ptr = self.table.intern(TypeKind::Pointer {
                target: env_ty,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            fb.emit(InstructionV2::HeapAllocAt {
                ptr_ty: env_ptr,
                count_on_stack: false,
                source: self.sp(),
            });
            let env_slot = fb.alloc_local(env_ptr);
            fb.emit(InstructionV2::Local(env_slot, env_ptr));
            fb.emit(InstructionV2::StoreLocal(env_slot));
            for (i, (n, t, by_ref)) in captures.iter().enumerate() {
                fb.emit(InstructionV2::LoadLocal(env_slot));
                let ft = self.ty(t);
                let fp = self.table.intern(TypeKind::Pointer {
                    target: ft,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: env_ptr,
                    field_idx: i,
                    out_ptr_ty: fp,
                });
                // Load the captured variable (by value or by ref)
                let var_e = CheckedExpr {
                    kind: CheckedExprKind::Var(n.clone()),
                    ty: t.clone(),
                    cat: ValueCat::LValue,
                    span: 0..0,
                };
                let _ = by_ref;
                self.lower_expr(fb, &var_e, bag);
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: fp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            fb.emit(InstructionV2::LoadLocal(env_slot));
            let closure_ft = lam
                .as_ref()
                .map(|l| self.lambda_closure_ft(l))
                .unwrap_or_else(|| {
                    self.table.intern(TypeKind::Func {
                        params: vec![],
                        results: vec![],
                        is_closure: true,
                    })
                });
            fb.emit(InstructionV2::MakeClosure {
                func_ty: closure_ft,
                function: fn_idx,
                env_ptr_ty: Some(env_ptr),
            });
        }
    }
}

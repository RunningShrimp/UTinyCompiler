use super::*;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_function(&mut self, f: &CheckedFunc, bag: &mut DiagnosticBag) {
        let Some(fn_idx) = self.fn_sigs.get(&f.mangled).and_then(|s| s.local_idx) else {
            return;
        };
        let param_tys: Vec<TypeId> = f.params.iter().map(|p| self.ty(&p.ty)).collect();
        let ret_count = if matches!(f.ret_type, CppType::Void) {
            0
        } else {
            1
        };
        let mut fb = FnBuilder::new(param_tys.clone(), ret_count);
        fb.ret_ty = f.ret_type.clone();
        // Bind parameters: `this` and reference params keep pointers; value params get cells.
        let mut slot_of: Vec<usize> = Vec::new();
        for (i, p) in f.params.iter().enumerate() {
            if p.is_this || p.ty.is_ref() {
                // slot holds the pointer directly (this: *Class; ref param: *T)
                let slot_ty = self.ty(&p.ty);
                let slot = fb.alloc_local(slot_ty);
                fb.emit(InstructionV2::Local(slot, slot_ty));
                fb.emit(InstructionV2::LoadLocal(i));
                fb.emit(InstructionV2::StoreLocal(slot));
                slot_of.push(slot);
            } else {
                let pt = self.ptr_ty(&p.ty);
                let slot = fb.alloc_local(pt);
                fb.emit(InstructionV2::Local(slot, pt));
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: pt,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(slot));
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::LoadLocal(i));
                let vt = self.ty(&p.ty);
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: pt,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                let _ = vt;
                slot_of.push(slot);
            }
        }
        for (i, p) in f.params.iter().enumerate() {
            let base = p.ty.strip_ref().clone();
            fb.declare(&p.name, slot_of[i], &base);
        }
        self.materialize_globals(&mut fb, bag);

        fb.push_scope();
        fb.emit(InstructionV2::ScopeEnter);
        fb.scope_depth += 1;

        // Constructor preludes
        if f.is_ctor {
            let cname = f.owner_class.clone().unwrap_or_default();
            // Base inits
            for (base_class, ctor_mangled, args) in &f.ctor_base_inits {
                let bfield = self
                    .unit
                    .classes
                    .get(&cname)
                    .and_then(|ci| ci.bases.iter().find(|b| &b.base_class == base_class))
                    .map(|b| b.field_idx);
                if let Some(bf) = bfield {
                    // this->base subobject pointer
                    let this_slot = fb.lookup("this").map(|(s, _)| s).unwrap_or(0);
                    fb.emit(InstructionV2::LoadLocal(this_slot));
                    let this_ptr_ty = self.class_ty(&cname);
                    let this_p = self.table.intern(TypeKind::Pointer {
                        target: this_ptr_ty,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    let base_ir = self.class_ty(base_class);
                    let base_p = self.table.intern(TypeKind::Pointer {
                        target: base_ir,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    fb.emit(InstructionV2::FieldPtr {
                        ptr_ty: this_p,
                        field_idx: bf,
                        out_ptr_ty: base_p,
                    });
                    let tmp = fb.alloc_local(base_p);
                    fb.emit(InstructionV2::Local(tmp, base_p));
                    fb.emit(InstructionV2::StoreLocal(tmp));
                    // Receiver (base subobject) first, then args
                    if let Some(cm) = ctor_mangled {
                        fb.emit(InstructionV2::LoadLocal(tmp));
                        self.lower_call_args(&mut fb, cm, args, bag);
                        match self.call_target(cm) {
                            CallTarget::Direct(idx) => {
                                fb.emit(InstructionV2::CallDirect { function: idx });
                            }
                            CallTarget::Extern(idx) => {
                                fb.emit(InstructionV2::CallExtern { import_idx: idx });
                            }
                        }
                    }
                }
            }
            // Field inits
            for (field_idx, fty, init) in &f.ctor_field_inits {
                let this_slot = fb.lookup("this").map(|(s, _)| s).unwrap_or(0);
                fb.emit(InstructionV2::LoadLocal(this_slot));
                let cty = self.class_ty(&cname);
                let cp = self.table.intern(TypeKind::Pointer {
                    target: cty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let ft = self.ty(fty);
                let fp = self.table.intern(TypeKind::Pointer {
                    target: ft,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: cp,
                    field_idx: *field_idx,
                    out_ptr_ty: fp,
                });
                self.lower_expr(&mut fb, init, bag);
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: fp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            // Zero-init remaining scalar fields without defaults
            // (class-type fields were default-constructed by their own ctors only if needed)
            // Vptr setup for polymorphic classes
            self.emit_vptr_setup(&mut fb, &cname);
        }

        for s in &f.body {
            self.lower_stmt(&mut fb, s, bag);
        }

        // Destructor chains: member dtors (reverse decl order), then base dtors.
        if f.is_dtor {
            let cname = f.owner_class.clone().unwrap_or_default();
            for (field_idx, fty, dm) in &f.dtor_field_dtors {
                let this_slot = fb.lookup("this").map(|(s, _)| s).unwrap_or(0);
                fb.emit(InstructionV2::LoadLocal(this_slot));
                let cty = self.class_ty(&cname);
                let cp = self.table.intern(TypeKind::Pointer {
                    target: cty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let ft = self.ty(fty);
                let fp = self.table.intern(TypeKind::Pointer {
                    target: ft,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: cp,
                    field_idx: *field_idx,
                    out_ptr_ty: fp,
                });
                match self.call_target(dm) {
                    CallTarget::Direct(idx) => fb.emit(InstructionV2::CallDirect { function: idx }),
                    CallTarget::Extern(idx) => {
                        fb.emit(InstructionV2::CallExtern { import_idx: idx })
                    }
                }
            }
            for (base_idx, base_class, dm) in &f.dtor_base_dtors {
                let this_slot = fb.lookup("this").map(|(s, _)| s).unwrap_or(0);
                fb.emit(InstructionV2::LoadLocal(this_slot));
                let cty = self.class_ty(&cname);
                let cp = self.table.intern(TypeKind::Pointer {
                    target: cty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let bt = self.class_ty(base_class);
                let bp = self.table.intern(TypeKind::Pointer {
                    target: bt,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: cp,
                    field_idx: *base_idx,
                    out_ptr_ty: bp,
                });
                match self.call_target(dm) {
                    CallTarget::Direct(idx) => fb.emit(InstructionV2::CallDirect { function: idx }),
                    CallTarget::Extern(idx) => {
                        fb.emit(InstructionV2::CallExtern { import_idx: idx })
                    }
                }
            }
        }

        // Implicit `return 0` for main / fallthrough return
        if f.is_ctor || f.is_dtor || matches!(f.ret_type, CppType::Void) {
            if !fb.sealed() {
                let sd = fb.scope_depth;
                self.emit_scope_exits(&mut fb, sd);
                fb.seal(TerminatorV2::Return { count: 0 });
            }
        } else if !fb.sealed() {
            // main implicit return 0 (I32Return policy) / non-void fallthrough
            // safety net — the zero must have the function's result type.
            let rt = self.ty(&f.ret_type);
            match &f.ret_type {
                CppType::Bool => fb.emit(InstructionV2::ConstBool(false)),
                CppType::Float | CppType::Double => {
                    fb.emit(InstructionV2::ConstFloat { ty: rt, bits: 0 })
                }
                CppType::Pointer { .. } | CppType::NullptrT | CppType::FuncPtr { .. } => {
                    fb.emit(InstructionV2::ConstNull(rt))
                }
                CppType::Class(cn) if cn == "std::string" || cn == "std::string_view" => {
                    fb.emit(InstructionV2::ConstString(Vec::new()))
                }
                _ if f.ret_type.is_int() || matches!(f.ret_type, CppType::Enum(_)) => {
                    fb.emit(InstructionV2::ConstInt { ty: rt, bits: 0 })
                }
                _ => fb.emit(InstructionV2::ZeroInit(rt)),
            }
            let sd = fb.scope_depth;
            self.emit_scope_exits(&mut fb, sd);
            fb.seal(TerminatorV2::Return { count: 1 });
        }

        let done = FunctionIrV2 {
            name: f.mangled.clone(),
            params: param_tys,
            results: if ret_count == 1 {
                vec![self.ty(&f.ret_type)]
            } else {
                Vec::new()
            },
            entry: 0,
            blocks: fb.blocks,
        };
        self.functions[fn_idx] = done;
    }

    fn emit_vptr_setup(&mut self, fb: &mut FnBuilder, cname: &str) {
        // Abstract classes are never directly constructed; their derived ctor
        // overwrites the vptr, so skip emitting vptr setup for them.
        if self
            .unit
            .classes
            .get(cname)
            .is_some_and(|ci| ci.is_abstract())
        {
            return;
        }
        let Some(layout) = self.layouts.get(cname).cloned() else {
            let _ = self.class_ty(cname);
            let Some(layout) = self.layouts.get(cname).cloned() else {
                return;
            };
            return self.emit_vptr_setup_with(fb, cname, &layout);
        };
        self.emit_vptr_setup_with(fb, cname, &layout);
    }
}

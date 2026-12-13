use super::*;

// ============================================================================
// Operators, casts, calls
// ============================================================================

impl<'u> Lowerer<'u> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn lower_virtual_call(
        &mut self,
        fb: &mut FnBuilder,
        receiver: &CheckedExpr,
        base_class: &str,
        slot: usize,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        // Receiver pointer: only genuine pointer-typed receivers evaluate directly
        // to a pointer; object and reference receivers take their address (which
        // for a reference is the pointee pointer itself).
        if matches!(receiver.ty, CppType::Pointer { .. } | CppType::NullptrT) {
            self.lower_expr(fb, receiver, bag);
        } else {
            self.lower_addr_of(fb, receiver, bag);
        }
        // Load the vptr interface from the object's vptr field (path 0)
        let base_ir = self.class_ty(base_class);
        let base_ptr = self.table.intern(TypeKind::Pointer {
            target: base_ir,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        // Determine the vptr path within base_class
        let vpath = self.primary_vptr_path(base_class);
        let mut cur = base_class.to_owned();
        for fidx in &vpath {
            let cur_ir = self.class_ty(&cur);
            let cp = self.table.intern(TypeKind::Pointer {
                target: cur_ir,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            let next = self
                .unit
                .classes
                .get(&cur)
                .and_then(|c| c.bases.iter().find(|b| b.field_idx == *fidx))
                .map(|b| b.base_class.clone())
                .unwrap_or_default();
            let next_ir = self.class_ty(&next);
            let out = self.table.intern(TypeKind::Pointer {
                target: next_ir,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            fb.emit(InstructionV2::FieldPtr {
                ptr_ty: cp,
                field_idx: *fidx,
                out_ptr_ty: out,
            });
            cur = next;
        }
        // Remap the declaration-order slot to the name-sorted interface position
        let order = self.sorted_slot_order(base_class);
        let method_idx = order.iter().position(|&s| s == slot).unwrap_or(slot);
        // Final FieldPtr to the vptr interface field (index 0)
        let iface_ty = self.iface_ty_for(base_class);
        let cur_ir = self.class_ty(&cur);
        let cp = self.table.intern(TypeKind::Pointer {
            target: cur_ir,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let iface_ptr = self.table.intern(TypeKind::Pointer {
            target: iface_ty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::FieldPtr {
            ptr_ty: cp,
            field_idx: 0,
            out_ptr_ty: iface_ptr,
        });
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: iface_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
        let _ = base_ptr;
        // The interface value wraps the payload pointer; but our payload is *derived*,
        // while we currently have *base. We stored payload=this (derived ptr) at construction.
        // CallInterfaceAt expects the interface value on the stack: [iface, args...]
        // Reference parameters (from the vtable slot signature) take addresses.
        let slot_params: Vec<CppType> = self
            .unit
            .classes
            .get(base_class)
            .and_then(|c| c.vtable.get(slot))
            .map(|s| s.param_types.clone())
            .unwrap_or_default();
        for (i, a) in args.iter().enumerate() {
            let is_ref = slot_params.get(i).is_some_and(|p| p.is_ref());
            if is_ref && !matches!(a.ty, CppType::Pointer { .. } | CppType::NullptrT) {
                self.lower_arg_addr(fb, a, bag);
            } else {
                self.lower_expr(fb, a, bag);
            }
        }
        fb.emit(InstructionV2::CallInterfaceAt {
            iface_ty,
            method_idx,
            source: self.sp(),
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn lower_construct(
        &mut self,
        fb: &mut FnBuilder,
        class_name: &str,
        ctor_mangled: Option<&str>,
        args: &[CheckedExpr],
        _is_aggregate: bool,
        _result_ty: &CppType,
        bag: &mut DiagnosticBag,
    ) {
        // Allocate a temporary object, run ctor, return by value
        let cty = self.class_ty(class_name);
        let cp = self.table.intern(TypeKind::Pointer {
            target: cty,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::StackAllocAt {
            ptr_ty: cp,
            count_on_stack: false,
            readonly: false,
            source: self.sp(),
        });
        let slot = fb.alloc_local(cp);
        fb.emit(InstructionV2::Local(slot, cp));
        fb.emit(InstructionV2::StoreLocal(slot));
        if _is_aggregate {
            // Aggregate: store fields from InitList arg
            if let Some(first) = args.first() {
                if let CheckedExprKind::InitList(elems) = &first.kind {
                    for (i, el) in elems.iter().enumerate() {
                        let ft = self.ty(&el.ty);
                        let fp = self.table.intern(TypeKind::Pointer {
                            target: ft,
                            qualifiers: Qualifiers::default(),
                            allow_arithmetic: true,
                        });
                        let i64t = self.table.i64_id();
                        fb.emit(InstructionV2::LoadLocal(slot));
                        fb.emit(InstructionV2::ConstInt {
                            ty: i64t,
                            bits: i as u64,
                        });
                        fb.emit(InstructionV2::PtrAddAt {
                            ptr_ty: fp,
                            source: self.sp(),
                        });
                        self.lower_expr(fb, el, bag);
                        fb.emit(InstructionV2::StorePtrAt {
                            ptr_ty: fp,
                            volatile: false,
                            atomic: false,
                            source: self.sp(),
                        });
                    }
                } else {
                    fb.emit(InstructionV2::LoadLocal(slot));
                    self.lower_expr(fb, first, bag);
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: cp,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                }
            }
        } else {
            fb.emit(InstructionV2::LoadLocal(slot));
            if let Some(cm) = ctor_mangled {
                self.lower_call_args(fb, cm, args, bag);
            }
            if let Some(cm) = ctor_mangled {
                match self.call_target(cm) {
                    CallTarget::Direct(idx) => fb.emit(InstructionV2::CallDirect { function: idx }),
                    CallTarget::Extern(idx) => {
                        fb.emit(InstructionV2::CallExtern { import_idx: idx })
                    }
                }
            }
            // Vptr setup for polymorphic
            self.emit_vptr_setup_for_var(fb, class_name, slot);
        }
        // Load the object by value
        fb.emit(InstructionV2::LoadLocal(slot));
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: cp,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn lower_field_access(
        &mut self,
        fb: &mut FnBuilder,
        base: &CheckedExpr,
        is_arrow: bool,
        _owner_class: &str,
        field_idx: usize,
        base_path: &[usize],
        bag: &mut DiagnosticBag,
    ) {
        // LValue class objects live in pointer-convention slots: their field
        // access goes through the FieldPtr/LoadPtrAt walk. Only a PRValue
        // aggregate actually sitting on the operand stack uses ProjectField.
        if is_arrow || !matches!(base.ty, CppType::Class(_)) || base.cat == ValueCat::LValue {
            // Pointer path: addr_of base then FieldPtr chain
            self.lower_addr_of(fb, base, bag);
            let mut cur_ty = base.ty.strip_ref().clone();
            if let CppType::Pointer { pointee, .. } = cur_ty {
                cur_ty = (*pointee).clone();
            }
            for fidx in base_path.iter().chain(std::iter::once(&field_idx)) {
                let cur_ir = self.ty(&cur_ty);
                let cp = self.table.intern(TypeKind::Pointer {
                    target: cur_ir,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let next_ir = self.field_type_of(&cur_ty, *fidx);
                let out = self.table.intern(TypeKind::Pointer {
                    target: next_ir,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: cp,
                    field_idx: *fidx,
                    out_ptr_ty: out,
                });
                cur_ty = self.field_cpp_type_of(&cur_ty, *fidx);
            }
            // Load the field value: after the walk, cur_ty IS the final field type
            let final_ir = self.ty(&cur_ty);
            let final_ptr = self.table.intern(TypeKind::Pointer {
                target: final_ir,
                qualifiers: Qualifiers::default(),
                allow_arithmetic: true,
            });
            fb.emit(InstructionV2::LoadPtrAt {
                ptr_ty: final_ptr,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
            if cur_ty.is_ref() {
                // Reference member via the pointer walk: the slot value IS
                // the bound address; reading `r` reads `*r` (C++ [expr.ref]).
                let ref_ir = self.ty(&cur_ty);
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: ref_ir,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
        } else {
            // Value path: ProjectField from the struct value
            self.lower_expr(fb, base, bag);
            let mut cur_ty = base.ty.strip_ref().clone();
            for fidx in base_path.iter().chain(std::iter::once(&field_idx)) {
                let cur_ir = self.ty(&cur_ty);
                fb.emit(InstructionV2::ProjectField {
                    ty: cur_ir,
                    field_idx: *fidx,
                });
                cur_ty = self.field_cpp_type_of(&cur_ty, *fidx);
            }
            if cur_ty.is_ref() {
                // Reference member: the projected value IS the bound address;
                // reading `r` reads `*r` (reference transparency).
                let ref_ir = self.ty(&cur_ty);
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: ref_ir,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
        }
    }
}

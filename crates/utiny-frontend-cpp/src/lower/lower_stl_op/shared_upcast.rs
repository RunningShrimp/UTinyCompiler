use super::*;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_stl_shared_upcast(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::SharedUpcast {
                from_elem,
                to_elem,
                base_field_path,
            } => {
                // Rebuild the control-shared struct for the target type:
                // adjust the object pointer along the base path, keep ctrl.
                let from_cn = format!("std::shared_ptr<{}>", from_elem.display());
                let to_cn = format!("std::shared_ptr<{}>", to_elem.display());
                let from_ty = self.class_ty(&from_cn);
                let to_ty = self.class_ty(&to_cn);
                let from_ptr = self.table.intern(TypeKind::Pointer {
                    target: from_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let to_ptr = self.table.intern(TypeKind::Pointer {
                    target: to_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                // Materialize the source struct
                self.lower_expr(fb, &args[0], bag);
                let v_slot = fb.alloc_local(from_ty);
                fb.emit(InstructionV2::Local(v_slot, from_ty));
                fb.emit(InstructionV2::StoreLocal(v_slot));
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: from_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                let cell = fb.alloc_local(from_ptr);
                fb.emit(InstructionV2::Local(cell, from_ptr));
                fb.emit(InstructionV2::StoreLocal(cell));
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::LoadLocal(v_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: from_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                // Extract ctrl (field 1)
                let ctrl_ptr = self.shared_ctrl_ptr_ty();
                let ctrl_pptr = self.table.intern(TypeKind::Pointer {
                    target: ctrl_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: from_ptr,
                    field_idx: 1,
                    out_ptr_ty: ctrl_pptr,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: ctrl_pptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                let c_slot = fb.alloc_local(ctrl_ptr);
                fb.emit(InstructionV2::Local(c_slot, ctrl_ptr));
                fb.emit(InstructionV2::StoreLocal(c_slot));
                // Extract object pointer (field 0) and walk the base path
                let from_raw = self.ty(from_elem);
                let from_raw_ptr = self.table.intern(TypeKind::Pointer {
                    target: from_raw,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let from_raw_pptr = self.table.intern(TypeKind::Pointer {
                    target: from_raw_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: from_ptr,
                    field_idx: 0,
                    out_ptr_ty: from_raw_pptr,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: from_raw_pptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                let _ = from_raw_ptr;
                let mut cur_cpp = from_elem.clone();
                for fidx in base_field_path {
                    let cur_ir = self.ty(&cur_cpp);
                    let cp = self.table.intern(TypeKind::Pointer {
                        target: cur_ir,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    let next_cpp = self.field_cpp_type_of(&cur_cpp, *fidx);
                    let next_ir = self.ty(&next_cpp);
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
                    cur_cpp = next_cpp;
                }
                let to_raw = self.ty(to_elem);
                let to_raw_ptr = self.table.intern(TypeKind::Pointer {
                    target: to_raw,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let p_slot = fb.alloc_local(to_raw_ptr);
                fb.emit(InstructionV2::Local(p_slot, to_raw_ptr));
                fb.emit(InstructionV2::StoreLocal(p_slot));
                // Lvalue sources share ownership: strong++
                if args[0].cat == ValueCat::LValue {
                    let i64t = self.table.i64_id();
                    let strong_ptr = self.table.intern(TypeKind::Pointer {
                        target: i64t,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    fb.emit(InstructionV2::LoadLocal(c_slot));
                    fb.emit(InstructionV2::FieldPtr {
                        ptr_ty: ctrl_ptr,
                        field_idx: 0,
                        out_ptr_ty: strong_ptr,
                    });
                    fb.emit(InstructionV2::LoadLocal(c_slot));
                    fb.emit(InstructionV2::FieldPtr {
                        ptr_ty: ctrl_ptr,
                        field_idx: 0,
                        out_ptr_ty: strong_ptr,
                    });
                    fb.emit(InstructionV2::LoadPtrAt {
                        ptr_ty: strong_ptr,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
                    fb.emit(InstructionV2::IntOpAt {
                        ty: i64t,
                        op: IntOp::Add,
                        overflow: OverflowMode::Wrapping,
                        source: self.sp(),
                    });
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: strong_ptr,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                }
                // Build the target struct
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: to_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                let out_slot = fb.alloc_local(to_ptr);
                fb.emit(InstructionV2::Local(out_slot, to_ptr));
                fb.emit(InstructionV2::StoreLocal(out_slot));
                let to_raw_pptr = self.table.intern(TypeKind::Pointer {
                    target: to_raw_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(out_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: to_ptr,
                    field_idx: 0,
                    out_ptr_ty: to_raw_pptr,
                });
                fb.emit(InstructionV2::LoadLocal(p_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: to_raw_pptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(out_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: to_ptr,
                    field_idx: 1,
                    out_ptr_ty: ctrl_pptr,
                });
                fb.emit(InstructionV2::LoadLocal(c_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ctrl_pptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(out_slot));
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: to_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            _ => unreachable!("shared_upcast STL operations are dispatched from lower_stl_op"),
        }
    }
}

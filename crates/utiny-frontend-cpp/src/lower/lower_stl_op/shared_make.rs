use super::*;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_stl_shared_make(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::SharedMake(inner, dtor) => {
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                // 1. obj = HeapAlloc(T); construct
                fb.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: pt,
                    count_on_stack: false,
                    source: self.sp(),
                });
                let obj_slot = fb.alloc_local(pt);
                fb.emit(InstructionV2::Local(obj_slot, pt));
                fb.emit(InstructionV2::StoreLocal(obj_slot));
                if let CppType::Class(cn) = inner {
                    if self.unit.classes.contains_key(cn) {
                        let ctor = if args.is_empty() {
                            self.default_ctor(cn)
                        } else {
                            self.find_ctor_mangled(cn, args.len())
                        };
                        if let Some(cm) = ctor {
                            fb.emit(InstructionV2::LoadLocal(obj_slot));
                            self.lower_call_args(fb, &cm, args, bag);
                            match self.call_target(&cm) {
                                CallTarget::Direct(idx) => {
                                    fb.emit(InstructionV2::CallDirect { function: idx })
                                }
                                CallTarget::Extern(idx) => {
                                    fb.emit(InstructionV2::CallExtern { import_idx: idx })
                                }
                            }
                        }
                        self.emit_vptr_setup_for_var(fb, cn, obj_slot);
                    } else if !args.is_empty() {
                        fb.emit(InstructionV2::LoadLocal(obj_slot));
                        self.lower_expr(fb, &args[0], bag);
                        fb.emit(InstructionV2::StorePtrAt {
                            ptr_ty: pt,
                            volatile: false,
                            atomic: false,
                            source: self.sp(),
                        });
                    }
                } else if !args.is_empty() {
                    fb.emit(InstructionV2::LoadLocal(obj_slot));
                    self.lower_expr(fb, &args[0], bag);
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: pt,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                }
                // 2. ctrl block
                let ctrl = self.shared_ctrl_ty();
                let ctrl_ptr = self.table.intern(TypeKind::Pointer {
                    target: ctrl,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: ctrl_ptr,
                    count_on_stack: false,
                    source: self.sp(),
                });
                let ctrl_slot = fb.alloc_local(ctrl_ptr);
                fb.emit(InstructionV2::Local(ctrl_slot, ctrl_ptr));
                fb.emit(InstructionV2::StoreLocal(ctrl_slot));
                let i64t = self.table.i64_id();
                let i64_ptr = self.table.intern(TypeKind::Pointer {
                    target: i64t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                // strong = 1
                fb.emit(InstructionV2::LoadLocal(ctrl_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: ctrl_ptr,
                    field_idx: 0,
                    out_ptr_ty: i64_ptr,
                });
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: i64_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                // obj field = obj ptr (as *i8)
                let i8t = self.table.i8_id();
                let any_ptr = self.table.intern(TypeKind::Pointer {
                    target: i8t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let any_ptr_ptr = self.table.intern(TypeKind::Pointer {
                    target: any_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(ctrl_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: ctrl_ptr,
                    field_idx: 1,
                    out_ptr_ty: any_ptr_ptr,
                });
                fb.emit(InstructionV2::LoadLocal(obj_slot));
                fb.emit(InstructionV2::CastAt {
                    from: pt,
                    to: any_ptr,
                    mode: CastMode::PtrToPtr,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: any_ptr_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                // dtor field = &__cpp_delete_T (a plain Func value)
                let deleter = self.shared_deleter(inner, dtor.clone());
                let dtor_fn_ty = self.table.intern(TypeKind::Func {
                    params: vec![any_ptr],
                    results: vec![],
                    is_closure: false,
                });
                let dtor_field_ptr = self.table.intern(TypeKind::Pointer {
                    target: dtor_fn_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(ctrl_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: ctrl_ptr,
                    field_idx: 2,
                    out_ptr_ty: dtor_field_ptr,
                });
                fb.emit(InstructionV2::ConstFunc {
                    ty: dtor_fn_ty,
                    function: deleter,
                });
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: dtor_field_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                // 3. build shared_ptr struct { ptr: obj, ctrl }
                let sp_cn = format!("std::shared_ptr<{}>", inner.display());
                let sp_ty = self.class_ty(&sp_cn);
                let sp_ptr = self.table.intern(TypeKind::Pointer {
                    target: sp_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: sp_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                let sp_slot = fb.alloc_local(sp_ptr);
                fb.emit(InstructionV2::Local(sp_slot, sp_ptr));
                fb.emit(InstructionV2::StoreLocal(sp_slot));
                fb.emit(InstructionV2::LoadLocal(sp_slot));
                let pp = self.table.intern(TypeKind::Pointer {
                    target: pt,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: sp_ptr,
                    field_idx: 0,
                    out_ptr_ty: pp,
                });
                fb.emit(InstructionV2::LoadLocal(obj_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: pp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(sp_slot));
                let cp = self.table.intern(TypeKind::Pointer {
                    target: ctrl_ptr,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: sp_ptr,
                    field_idx: 1,
                    out_ptr_ty: cp,
                });
                fb.emit(InstructionV2::LoadLocal(ctrl_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: cp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(sp_slot));
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: sp_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            _ => unreachable!("shared_make STL operations are dispatched from lower_stl_op"),
        }
    }
}

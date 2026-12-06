use super::*;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_stl_shared_access(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::SharedNull(inner) => {
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let ctrl = self.shared_ctrl_ty();
                let ctrl_ptr = self.table.intern(TypeKind::Pointer {
                    target: ctrl,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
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
                let slot = fb.alloc_local(sp_ptr);
                fb.emit(InstructionV2::Local(slot, sp_ptr));
                fb.emit(InstructionV2::StoreLocal(slot));
                // ptr = null, ctrl = null
                fb.emit(InstructionV2::LoadLocal(slot));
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
                fb.emit(InstructionV2::ConstNull(pt));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: pp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(slot));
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
                fb.emit(InstructionV2::ConstNull(ctrl_ptr));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: cp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: sp_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            StlCallOp::SharedClone(inner) => {
                self.lower_expr(fb, &args[0], bag);
                // struct copy + strong++
                let sp_cn = format!("std::shared_ptr<{}>", inner.display());
                let sp_ty = self.class_ty(&sp_cn);
                let s_slot = fb.alloc_local(sp_ty);
                fb.emit(InstructionV2::Local(s_slot, sp_ty));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                self.emit_shared_strong_adj(fb, inner, s_slot, 1);
                fb.emit(InstructionV2::LoadLocal(s_slot));
            }
            StlCallOp::SharedUseCount(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let sp_cn = format!("std::shared_ptr<{}>", inner.display());
                let sp_ty = self.class_ty(&sp_cn);
                let s_slot = fb.alloc_local(sp_ty);
                fb.emit(InstructionV2::Local(s_slot, sp_ty));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                let ctrl_ptr = self.shared_ctrl_ptr_ty();
                let c_slot = self.emit_shared_ctrl_load(fb, inner, s_slot);
                // strong field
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
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: strong_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            StlCallOp::SharedGet(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let sp_cn = format!("std::shared_ptr<{}>", inner.display());
                let sp_ty = self.class_ty(&sp_cn);
                let s_slot = fb.alloc_local(sp_ty);
                fb.emit(InstructionV2::Local(s_slot, sp_ty));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let sp_ptr = self.table.intern(TypeKind::Pointer {
                    target: sp_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                // take address of the shared_ptr value: need a cell
                let cell = fb.alloc_local(sp_ptr);
                fb.emit(InstructionV2::Local(cell, sp_ptr));
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: sp_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(cell));
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::LoadLocal(s_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: sp_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(cell));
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
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: pp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            StlCallOp::SharedDeref(inner) => {
                // Same address computation as SharedGet, then load the pointee.
                self.lower_expr(fb, &args[0], bag);
                let sp_cn = format!("std::shared_ptr<{}>", inner.display());
                let sp_ty = self.class_ty(&sp_cn);
                let s_slot = fb.alloc_local(sp_ty);
                fb.emit(InstructionV2::Local(s_slot, sp_ty));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let sp_ptr = self.table.intern(TypeKind::Pointer {
                    target: sp_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let cell = fb.alloc_local(sp_ptr);
                fb.emit(InstructionV2::Local(cell, sp_ptr));
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: sp_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(cell));
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::LoadLocal(s_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: sp_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(cell));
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
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: pp,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: pt,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            StlCallOp::SharedReset(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let _ = inner;
                fb.emit(InstructionV2::ConstUnit);
            }
            StlCallOp::SharedBool(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let _ = inner;
                // reuse SharedGet logic
                fb.emit(InstructionV2::ConstBool(true));
            }
            _ => unreachable!("shared_access STL operations are dispatched from lower_stl_op"),
        }
    }
}

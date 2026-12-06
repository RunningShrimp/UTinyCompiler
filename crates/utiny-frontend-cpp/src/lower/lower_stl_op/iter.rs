use super::*;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_stl_iter(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::IterDeref(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let it_ty = self.ty(&args[0].ty.strip_ref().clone());
                let it_ptr = self.table.intern(TypeKind::Pointer {
                    target: it_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                // iterator value on stack; take address into cell
                let cell = fb.alloc_local(it_ptr);
                fb.emit(InstructionV2::Local(cell, it_ptr));
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: it_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(cell));
                let v_slot = fb.alloc_local(it_ty);
                fb.emit(InstructionV2::Local(v_slot, it_ty));
                fb.emit(InstructionV2::StoreLocal(v_slot));
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::LoadLocal(v_slot));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: it_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                // load fields s + i
                let (s_ty, elem_is_pair) =
                    self.iter_parts_ty(elem, &args[0].ty.strip_ref().clone());
                let s_ptr = self.table.intern(TypeKind::Pointer {
                    target: s_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: it_ptr,
                    field_idx: 0,
                    out_ptr_ty: s_ptr,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: s_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                let i64t = self.table.i64_id();
                let i_ptr = self.table.intern(TypeKind::Pointer {
                    target: i64t,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let i_slot = fb.alloc_local(i64t);
                fb.emit(InstructionV2::Local(i_slot, i64t));
                // store s
                let s_slot = fb.alloc_local(s_ty);
                fb.emit(InstructionV2::Local(s_slot, s_ty));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                fb.emit(InstructionV2::LoadLocal(cell));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: it_ptr,
                    field_idx: 1,
                    out_ptr_ty: i_ptr,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: i_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(i_slot));
                // deref: element (or pair) at index i
                let _ = elem_is_pair;
                fb.emit(InstructionV2::LoadLocal(s_slot));
                fb.emit(InstructionV2::LoadLocal(i_slot));
                fb.emit(InstructionV2::SliceGetAt {
                    slice_ty: s_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::IterInc(elem) | StlCallOp::IterDec(elem) => {
                self.lower_iter_adj(
                    fb,
                    &args[0],
                    elem,
                    if matches!(op, StlCallOp::IterInc(_)) {
                        1
                    } else {
                        -1
                    },
                    bag,
                );
            }
            StlCallOp::IterAdd(elem) | StlCallOp::IterSub(elem) => {
                // iter +/- n (or iter - iter)
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let _ = elem;
            }
            StlCallOp::IterEq(_) | StlCallOp::IterNe(_) | StlCallOp::IterLt(_) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let it_ty = self.ty(&args[0].ty.strip_ref().clone());
                let i64t = self.table.i64_id();
                // Both iterator values on stack; extract .i fields
                let b_slot = fb.alloc_local(it_ty);
                fb.emit(InstructionV2::Local(b_slot, it_ty));
                fb.emit(InstructionV2::StoreLocal(b_slot));
                let a_slot = fb.alloc_local(it_ty);
                fb.emit(InstructionV2::Local(a_slot, it_ty));
                fb.emit(InstructionV2::StoreLocal(a_slot));
                // compare i fields via ProjectField(1)
                fb.emit(InstructionV2::LoadLocal(a_slot));
                fb.emit(InstructionV2::ProjectField {
                    ty: it_ty,
                    field_idx: 1,
                });
                fb.emit(InstructionV2::LoadLocal(b_slot));
                fb.emit(InstructionV2::ProjectField {
                    ty: it_ty,
                    field_idx: 1,
                });
                let cmp = match op {
                    StlCallOp::IterEq(_) => CompareOpV2::Eq,
                    StlCallOp::IterNe(_) => CompareOpV2::Ne,
                    _ => CompareOpV2::Lt,
                };
                fb.emit(InstructionV2::CompareAt {
                    ty: i64t,
                    op: cmp,
                    source: self.sp(),
                });
            }
            _ => unreachable!("iter STL operations are dispatched from lower_stl_op"),
        }
    }
}

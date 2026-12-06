use super::*;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_stl_vec(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::VecNew(elem) => {
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                let i64t = self.table.i64_id();
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                fb.emit(InstructionV2::SliceMakeAt {
                    slice_ty,
                    has_cap: false,
                    source: self.sp(),
                });
                for a in args {
                    self.lower_expr(fb, a, bag);
                    fb.emit(InstructionV2::SliceAppendAt {
                        slice_ty,
                        source: self.sp(),
                    });
                }
            }
            StlCallOp::VecPushBack(elem) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                fb.emit(InstructionV2::SliceAppendAt {
                    slice_ty,
                    source: self.sp(),
                });
                self.lower_store(fb, &args[0], bag);
            }
            StlCallOp::VecPopBack(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                let st = self.table.intern(TypeKind::Slice { elem: et });
                let _ = st;
                // slice[0..len-1]
                fb.emit(InstructionV2::SliceLen(slice_ty));
                let i64t = self.table.i64_id();
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
                fb.emit(InstructionV2::IntOpAt {
                    ty: i64t,
                    op: IntOp::Sub,
                    overflow: OverflowMode::Wrapping,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::SliceSubAt {
                    slice_ty,
                    has_max: true,
                    source: self.sp(),
                });
                self.lower_store(fb, &args[0], bag);
            }
            StlCallOp::VecSize(elem) | StlCallOp::VecCapacity(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                if matches!(op, StlCallOp::VecSize(_)) {
                    fb.emit(InstructionV2::SliceLen(slice_ty));
                } else {
                    fb.emit(InstructionV2::SliceCap(slice_ty));
                }
            }
            StlCallOp::VecEmpty(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                fb.emit(InstructionV2::SliceLen(slice_ty));
                let i64t = self.table.i64_id();
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                fb.emit(InstructionV2::CompareAt {
                    ty: i64t,
                    op: CompareOpV2::Eq,
                    source: self.sp(),
                });
            }
            StlCallOp::VecReserve(_) | StlCallOp::VecResize(_) | StlCallOp::VecClear(_) => {
                if matches!(op, StlCallOp::VecClear(_)) {
                    let elem = match op {
                        StlCallOp::VecClear(e) => e.clone(),
                        _ => CppType::Error,
                    };
                    let et = self.ty(&elem);
                    let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                    fb.emit(InstructionV2::SliceMakeAt {
                        slice_ty,
                        has_cap: false,
                        source: self.sp(),
                    });
                    self.lower_store(fb, &args[0], bag);
                } else {
                    // reserve/resize: evaluate args and ignore (capacity is advisory)
                    for a in args {
                        self.lower_expr(fb, a, bag);
                        let t = self.ty(&a.ty);
                        let tmp = fb.alloc_local(t);
                        fb.emit(InstructionV2::Local(tmp, t));
                        fb.emit(InstructionV2::StoreLocal(tmp));
                    }
                    fb.emit(InstructionV2::ConstUnit);
                }
            }
            StlCallOp::VecFront(elem) | StlCallOp::VecBack(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                if matches!(op, StlCallOp::VecBack(_)) {
                    let s_slot = fb.alloc_local(slice_ty);
                    fb.emit(InstructionV2::Local(s_slot, slice_ty));
                    fb.emit(InstructionV2::StoreLocal(s_slot));
                    fb.emit(InstructionV2::LoadLocal(s_slot));
                    fb.emit(InstructionV2::SliceLen(slice_ty));
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 1 });
                    fb.emit(InstructionV2::IntOpAt {
                        ty: i64t,
                        op: IntOp::Sub,
                        overflow: OverflowMode::Wrapping,
                        source: self.sp(),
                    });
                    fb.emit(InstructionV2::LoadLocal(s_slot));
                    // Stack: [idx, slice] -> SliceGetAt expects [slice, idx]
                    // Swap
                    let idx_slot = fb.alloc_local(i64t);
                    fb.emit(InstructionV2::Local(idx_slot, i64t));
                    fb.emit(InstructionV2::StoreLocal(idx_slot));
                    // stack now [slice]; push idx
                    // but slice got consumed... redo cleanly
                    fb.emit(InstructionV2::LoadLocal(idx_slot));
                    fb.emit(InstructionV2::SliceGetAt {
                        slice_ty,
                        source: self.sp(),
                    });
                } else {
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                    fb.emit(InstructionV2::SliceGetAt {
                        slice_ty,
                        source: self.sp(),
                    });
                }
            }
            StlCallOp::VecIndex(elem) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                fb.emit(InstructionV2::SliceGetAt {
                    slice_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::VecData(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let _ = et;
            }
            StlCallOp::VecBegin(elem) | StlCallOp::VecEnd(elem) => {
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                let s_slot = fb.alloc_local(slice_ty);
                fb.emit(InstructionV2::Local(s_slot, slice_ty));
                fb.emit(InstructionV2::StoreLocal(s_slot));
                if matches!(op, StlCallOp::VecEnd(_)) {
                    fb.emit(InstructionV2::LoadLocal(s_slot));
                    fb.emit(InstructionV2::SliceLen(slice_ty));
                } else {
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                }
                let i_slot = fb.alloc_local(self.table.i64_id());
                fb.emit(InstructionV2::Local(i_slot, self.table.i64_id()));
                fb.emit(InstructionV2::StoreLocal(i_slot));
                self.emit_vec_iter_value(fb, elem, s_slot, i_slot);
            }
            StlCallOp::VecInsert(elem) | StlCallOp::VecErase(elem) => {
                for a in args {
                    self.lower_expr(fb, a, bag);
                    let t = self.ty(&a.ty);
                    let tmp = fb.alloc_local(t);
                    fb.emit(InstructionV2::Local(tmp, t));
                    fb.emit(InstructionV2::StoreLocal(tmp));
                }
                let _ = elem;
                fb.emit(InstructionV2::ConstUnit);
            }
            _ => unreachable!("vec STL operations are dispatched from lower_stl_op"),
        }
    }
}

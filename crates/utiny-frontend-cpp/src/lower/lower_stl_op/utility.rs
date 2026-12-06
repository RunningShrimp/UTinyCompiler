use super::*;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_stl_utility(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::PairMake(a, b) => {
                let pair_cn = format!("std::pair<{}, {}>", a.display(), b.display());
                let pair_ty = self.class_ty(&pair_cn);
                let pair_ptr = self.table.intern(TypeKind::Pointer {
                    target: pair_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: pair_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                let slot = fb.alloc_local(pair_ptr);
                fb.emit(InstructionV2::Local(slot, pair_ptr));
                fb.emit(InstructionV2::StoreLocal(slot));
                for (i, arg) in args.iter().enumerate() {
                    let ft = self.ty(&arg.ty);
                    let fp = self.table.intern(TypeKind::Pointer {
                        target: ft,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    fb.emit(InstructionV2::LoadLocal(slot));
                    fb.emit(InstructionV2::FieldPtr {
                        ptr_ty: pair_ptr,
                        field_idx: i,
                        out_ptr_ty: fp,
                    });
                    self.lower_expr(fb, arg, bag);
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: fp,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                }
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: pair_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            StlCallOp::BackInserter(elem) => {
                // pointer to the vector's cell
                self.lower_addr_of(fb, &args[0], bag);
                let _ = elem;
            }
            StlCallOp::BackInsertPush(elem) => {
                // args[0] = back_insert_iterator (*Slice), args[1] = value
                self.lower_expr(fb, &args[0], bag);
                let et = self.ty(elem);
                let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                let slice_ptr = self.table.intern(TypeKind::Pointer {
                    target: slice_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let vp_slot = fb.alloc_local(slice_ptr);
                fb.emit(InstructionV2::Local(vp_slot, slice_ptr));
                fb.emit(InstructionV2::StoreLocal(vp_slot));
                self.lower_expr(fb, &args[1], bag);
                let val_slot = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(val_slot, et));
                fb.emit(InstructionV2::StoreLocal(val_slot));
                fb.emit(InstructionV2::LoadLocal(vp_slot));
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: slice_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(val_slot));
                fb.emit(InstructionV2::SliceAppendAt {
                    slice_ty,
                    source: self.sp(),
                });
                // store back
                fb.emit(InstructionV2::LoadLocal(vp_slot));
                let tmp = fb.alloc_local(slice_ty);
                fb.emit(InstructionV2::Local(tmp, slice_ty));
                fb.emit(InstructionV2::StoreLocal(tmp));
                fb.emit(InstructionV2::LoadLocal(tmp));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: slice_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            _ => unreachable!("utility STL operations are dispatched from lower_stl_op"),
        }
    }
}

use super::*;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_init_list(
        &mut self,
        fb: &mut FnBuilder,
        e: &CheckedExpr,
        elems: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        // Build array value
        let arr_ty = self.ty(&e.ty);
        let len = elems.len() as u64;
        let _ = arr_ty;
        let elem_ty = elems
            .first()
            .map(|x| self.ty(&x.ty))
            .unwrap_or(self.table.i64_id());
        let slice_arr = self.table.intern(TypeKind::Array { elem: elem_ty, len });
        let arr_ptr_ty = self.table.intern(TypeKind::Pointer {
            target: slice_arr,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let slot = fb.alloc_local(arr_ptr_ty);
        fb.emit(InstructionV2::Local(slot, arr_ptr_ty));
        fb.emit(InstructionV2::StackAllocAt {
            ptr_ty: arr_ptr_ty,
            count_on_stack: false,
            readonly: false,
            source: self.sp(),
        });
        fb.emit(InstructionV2::StoreLocal(slot));
        for (i, el) in elems.iter().enumerate() {
            let ep = self.table.intern(TypeKind::Pointer {
                target: elem_ty,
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
                ptr_ty: ep,
                source: self.sp(),
            });
            self.lower_expr(fb, el, bag);
            fb.emit(InstructionV2::StorePtrAt {
                ptr_ty: ep,
                volatile: false,
                atomic: false,
                source: self.sp(),
            });
        }
        fb.emit(InstructionV2::LoadLocal(slot));
        let arr_ptr = self.table.intern(TypeKind::Pointer {
            target: slice_arr,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        fb.emit(InstructionV2::LoadPtrAt {
            ptr_ty: arr_ptr,
            volatile: false,
            atomic: false,
            source: self.sp(),
        });
    }
}

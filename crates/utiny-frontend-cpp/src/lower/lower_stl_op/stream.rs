use super::*;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_stl_stream(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::StreamWrite { is_err } => {
                // args[0] = chain base (i64 marker), args[1] = value to write
                self.lower_expr(fb, &args[0], bag);
                let base_tmp = fb.alloc_local(self.table.i64_id());
                let i64t = self.table.i64_id();
                fb.emit(InstructionV2::Local(base_tmp, i64t));
                fb.emit(InstructionV2::StoreLocal(base_tmp));
                self.emit_stream_write(fb, &args[1], *is_err, bag);
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
            }
            StlCallOp::OStringStreamNew => {
                let oss_ty = self.class_ty("std::ostringstream");
                let oss_ptr = self.table.intern(TypeKind::Pointer {
                    target: oss_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::StackAllocAt {
                    ptr_ty: oss_ptr,
                    count_on_stack: false,
                    readonly: false,
                    source: self.sp(),
                });
                let slot = fb.alloc_local(oss_ptr);
                fb.emit(InstructionV2::Local(slot, oss_ptr));
                fb.emit(InstructionV2::StoreLocal(slot));
                fb.emit(InstructionV2::LoadLocal(slot));
                let st = self.table.string_id();
                let sp2 = self.table.intern(TypeKind::Pointer {
                    target: st,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: oss_ptr,
                    field_idx: 0,
                    out_ptr_ty: sp2,
                });
                fb.emit(InstructionV2::ConstString(Vec::new()));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: sp2,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::LoadLocal(slot));
            }
            StlCallOp::OStringStreamWrite => {
                // args[0] = oss (lvalue, or the oss* chain marker), args[1] = value
                if matches!(args[0].ty, CppType::Pointer { .. }) {
                    self.lower_expr(fb, &args[0], bag);
                } else {
                    self.lower_addr_of(fb, &args[0], bag);
                }
                let oss_ty = self.class_ty("std::ostringstream");
                let oss_ptr = self.table.intern(TypeKind::Pointer {
                    target: oss_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let o_slot = fb.alloc_local(oss_ptr);
                fb.emit(InstructionV2::Local(o_slot, oss_ptr));
                fb.emit(InstructionV2::StoreLocal(o_slot));
                // buf = buf + format(arg)
                fb.emit(InstructionV2::LoadLocal(o_slot));
                let st = self.table.string_id();
                let sp2 = self.table.intern(TypeKind::Pointer {
                    target: st,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: oss_ptr,
                    field_idx: 0,
                    out_ptr_ty: sp2,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: sp2,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                self.emit_format_value(fb, &args[1], bag);
                fb.emit(InstructionV2::StringConcatAt { source: self.sp() });
                // store back into oss.buf (recompute the field address)
                let tmp = fb.alloc_local(st);
                fb.emit(InstructionV2::Local(tmp, st));
                fb.emit(InstructionV2::StoreLocal(tmp));
                fb.emit(InstructionV2::LoadLocal(o_slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: oss_ptr,
                    field_idx: 0,
                    out_ptr_ty: sp2,
                });
                fb.emit(InstructionV2::LoadLocal(tmp));
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: sp2,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
                // result: the oss address (for chaining further `<<` inserts)
                fb.emit(InstructionV2::LoadLocal(o_slot));
            }
            StlCallOp::OStringStreamStr => {
                self.lower_expr(fb, &args[0], bag);
                let oss_ty = self.class_ty("std::ostringstream");
                fb.emit(InstructionV2::ProjectField {
                    ty: oss_ty,
                    field_idx: 0,
                });
            }
            _ => unreachable!("stream STL operations are dispatched from lower_stl_op"),
        }
    }
}

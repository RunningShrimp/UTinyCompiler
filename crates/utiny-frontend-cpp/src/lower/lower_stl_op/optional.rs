use super::*;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_stl_optional(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::OptNone(inner) => {
                let opt_cn = format!("std::optional<{}>", inner.display());
                let opt_ty = self.class_ty(&opt_cn);
                fb.emit(InstructionV2::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 0,
                });
            }
            StlCallOp::OptSome(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let opt_cn = format!("std::optional<{}>", inner.display());
                let opt_ty = self.class_ty(&opt_cn);
                fb.emit(InstructionV2::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 1,
                });
            }
            StlCallOp::OptHasValue(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let opt_cn = format!("std::optional<{}>", inner.display());
                let opt_ty = self.class_ty(&opt_cn);
                fb.emit(InstructionV2::TaggedEnumTag { ty: opt_ty });
                let u32t = self.table.u32_id();
                fb.emit(InstructionV2::ConstInt { ty: u32t, bits: 1 });
                fb.emit(InstructionV2::CompareAt {
                    ty: u32t,
                    op: CompareOpV2::Eq,
                    source: self.sp(),
                });
            }
            StlCallOp::OptValue(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let opt_cn = format!("std::optional<{}>", inner.display());
                let opt_ty = self.class_ty(&opt_cn);
                fb.emit(InstructionV2::TaggedEnumPayloadAt {
                    ty: opt_ty,
                    variant_idx: 1,
                    field_idx: 0,
                    source: self.sp(),
                });
            }
            StlCallOp::OptValueOr(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let opt_cn = format!("std::optional<{}>", inner.display());
                let opt_ty = self.class_ty(&opt_cn);
                let o_slot = fb.alloc_local(opt_ty);
                fb.emit(InstructionV2::Local(o_slot, opt_ty));
                fb.emit(InstructionV2::StoreLocal(o_slot));
                let some_bb = fb.new_block();
                let none_bb = fb.new_block();
                let merge_bb = fb.new_block();
                let inner_t = self.ty(inner);
                let result = fb.alloc_local(inner_t);
                fb.emit(InstructionV2::Local(result, inner_t));
                fb.emit(InstructionV2::LoadLocal(o_slot));
                fb.emit(InstructionV2::TaggedEnumTag { ty: opt_ty });
                let u32t = self.table.u32_id();
                fb.emit(InstructionV2::ConstInt { ty: u32t, bits: 1 });
                fb.emit(InstructionV2::CompareAt {
                    ty: u32t,
                    op: CompareOpV2::Eq,
                    source: self.sp(),
                });
                fb.seal(TerminatorV2::Branch {
                    if_true: some_bb,
                    if_false: none_bb,
                });
                fb.goto(some_bb);
                fb.emit(InstructionV2::LoadLocal(o_slot));
                fb.emit(InstructionV2::TaggedEnumPayloadAt {
                    ty: opt_ty,
                    variant_idx: 1,
                    field_idx: 0,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge_bb });
                fb.goto(none_bb);
                self.lower_expr(fb, &args[1], bag);
                fb.emit(InstructionV2::StoreLocal(result));
                fb.seal(TerminatorV2::Jump { target: merge_bb });
                fb.goto(merge_bb);
                fb.emit(InstructionV2::LoadLocal(result));
            }
            StlCallOp::OptReset(inner) => {
                let opt_cn = format!("std::optional<{}>", inner.display());
                let opt_ty = self.class_ty(&opt_cn);
                fb.emit(InstructionV2::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 0,
                });
                self.lower_store(fb, &args[0], bag);
            }
            _ => unreachable!("optional STL operations are dispatched from lower_stl_op"),
        }
    }
}

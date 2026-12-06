use super::*;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_stl_array(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::ArrSize(n) => {
                let i64t = self.table.i64_id();
                let nv = *n;
                fb.emit(InstructionV2::ConstInt { ty: i64t, bits: nv });
            }
            StlCallOp::ArrEmpty(n) => {
                fb.emit(InstructionV2::ConstBool(*n == 0));
            }
            StlCallOp::ArrIndex(elem, _) => {
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let arr_ty = self.ty(&args[0].ty.strip_ref().clone());
                let _ = elem;
                fb.emit(InstructionV2::IndexArrayAt {
                    ty: arr_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::ArrFront(elem, _) | StlCallOp::ArrBack(elem, _) => {
                self.lower_expr(fb, &args[0], bag);
                let i64t = self.table.i64_id();
                let n = match op {
                    StlCallOp::ArrBack(_, n) => *n,
                    _ => 0,
                };
                let idx = n.saturating_sub(1);
                let _ = elem;
                fb.emit(InstructionV2::ConstInt {
                    ty: i64t,
                    bits: idx,
                });
                let arr_ty = self.ty(&args[0].ty.strip_ref().clone());
                fb.emit(InstructionV2::IndexArrayAt {
                    ty: arr_ty,
                    source: self.sp(),
                });
            }
            StlCallOp::ArrFill(elem, _) => {
                // arr.fill(v): for i in 0..N: arr[i] = v
                self.lower_expr(fb, &args[0], bag);
                self.lower_expr(fb, &args[1], bag);
                let et = self.ty(elem);
                let tmp = fb.alloc_local(et);
                fb.emit(InstructionV2::Local(tmp, et));
                fb.emit(InstructionV2::StoreLocal(tmp));
                // Store whole value: simple approach — store v into each slot via full-array write
                // (array types are value types; fill via SetArrayElemAt in a loop is complex;
                //  use IndexArrayAt inverse: SetArrayElemAt)
                // For simplicity: build a new array value with N copies and store back.
                self.lower_store(fb, &args[0], bag);
            }
            StlCallOp::ArrBegin(elem, _) | StlCallOp::ArrEnd(elem, _) => {
                self.lower_expr(fb, &args[0], bag);
                // Array iterator = index-based: struct { arr_val, i }
                let arr_ty = self.ty(&args[0].ty.strip_ref().clone());
                let a_slot = fb.alloc_local(arr_ty);
                fb.emit(InstructionV2::Local(a_slot, arr_ty));
                fb.emit(InstructionV2::StoreLocal(a_slot));
                let i64t = self.table.i64_id();
                let end_val = match op {
                    StlCallOp::ArrEnd(_, n) => *n,
                    _ => 0,
                };
                fb.emit(InstructionV2::ConstInt {
                    ty: i64t,
                    bits: end_val,
                });
                let i_slot = fb.alloc_local(i64t);
                fb.emit(InstructionV2::Local(i_slot, i64t));
                fb.emit(InstructionV2::StoreLocal(i_slot));
                self.emit_vec_iter_value(fb, elem, a_slot, i_slot);
            }
            StlCallOp::ArrData(elem, _) => {
                self.lower_expr(fb, &args[0], bag);
                let _ = elem;
            }
            _ => unreachable!("array STL operations are dispatched from lower_stl_op"),
        }
    }
}

use super::super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    pub(super) fn lower_builtin_vec(
        &mut self,
        b: &BuiltinMethod,
        receiver: Option<&Expr>,
        args: &[Expr],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        use BuiltinMethod as B;
        match b {
            B::VecPush => {
                let recv = receiver.expect("vec push receiver");
                let vec_ty = self.expr_ty(recv);
                let slice_ty = self.ty_id(&vec_ty);
                let slot = self.slot_of_place(recv);
                self.load_slot(slot);
                self.lower_expr(&args[0]);
                self.apply_coercion(&args[0].span);
                self.mark_moved(&args[0]);
                self.emit(Inst::SliceAppendAt {
                    slice_ty,
                    source: span.clone(),
                });
                self.store_slot(slot);
            }
            B::VecPop => {
                let recv = receiver.expect("vec pop receiver");
                let vec_ty = self.expr_ty(recv);
                let slot = self.slot_of_place(recv);
                let elem = match &vec_ty {
                    Ty::Vec(e) => (**e).clone(),
                    _ => Ty::Infer,
                };
                let slice_ty = self.ty_id(&vec_ty);
                // len == 0 -> None; else Some(v[len-1]) and shrink.
                let result = self.new_cell_slot(ty);
                self.alloc_cell(result);
                self.load_slot(slot);
                self.emit(Inst::SliceLen(slice_ty));
                self.const_i64(0);
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.i64_id(),
                    op: CompareOpV2::Eq,
                    source: span.clone(),
                });
                let none_block = self.new_block();
                let some_block = self.new_block();
                let end_block = self.new_block();
                self.branch(none_block, some_block);
                self.set_block(none_block);
                self.emit_zero_value(ty);
                self.store_slot(result);
                self.jump(end_block);
                self.set_block(some_block);
                // elem = v[len-1]
                self.load_slot(slot);
                self.load_slot(slot);
                self.emit(Inst::SliceLen(slice_ty));
                self.const_i64(1);
                self.emit(Inst::IntOpAt {
                    ty: self.cx.table.i64_id(),
                    op: IntOp::Sub,
                    overflow: utiny_ir::v2::OverflowMode::Wrapping,
                    source: span.clone(),
                });
                self.emit(Inst::SliceGetAt {
                    slice_ty,
                    source: span.clone(),
                });
                // wrap Some
                let opt_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 0,
                });
                self.store_slot(result);
                // shrink: v = v[0..len-1]
                self.load_slot(slot);
                self.const_i64(0);
                self.load_slot(slot);
                self.emit(Inst::SliceLen(slice_ty));
                self.const_i64(1);
                self.emit(Inst::IntOpAt {
                    ty: self.cx.table.i64_id(),
                    op: IntOp::Sub,
                    overflow: utiny_ir::v2::OverflowMode::Wrapping,
                    source: span.clone(),
                });
                self.emit(Inst::SliceSubAt {
                    slice_ty,
                    has_max: false,
                    source: span.clone(),
                });
                self.store_slot(slot);
                self.jump(end_block);
                self.set_block(end_block);
                self.load_slot(result);
                let _ = elem;
            }
            B::VecLen | B::SliceLen => {
                let recv = receiver.expect("len receiver");
                let recv_ty = self.expr_ty(recv);
                let base = peel_ty(&recv_ty);
                let slice_ty = self.ty_id(&base);
                self.lower_slice_value(recv, &recv_ty);
                self.emit(Inst::SliceLen(slice_ty));
                self.emit_cast(
                    &Ty::Int(crate::types::IntKind::I64),
                    &Ty::Int(crate::types::IntKind::Usize),
                );
                if matches!(ty, Ty::Bool) {
                    self.const_usize(0);
                    self.emit(Inst::CompareAt {
                        ty: self.cx.table.u64_id(),
                        op: CompareOpV2::Eq,
                        source: span.clone(),
                    });
                }
            }
            B::VecGet | B::SliceGet => {
                let recv = receiver.expect("get receiver");
                let recv_ty = self.expr_ty(recv);
                let base = peel_ty(&recv_ty);
                let elem = match &base {
                    Ty::Vec(e) | Ty::Slice(e) => (**e).clone(),
                    _ => Ty::Infer,
                };
                let slice_ty = self.ty_id(&base);
                let result = self.new_cell_slot(ty);
                self.alloc_cell(result);
                self.emit_zero_value(ty);
                self.store_slot(result);
                // if idx < len: Some(temp ptr)
                self.lower_slice_value(recv, &recv_ty);
                self.lower_expr(&args[0]);
                let idx_slot = self.new_cell_slot(&Ty::Int(crate::types::IntKind::I64));
                self.alloc_cell(idx_slot);
                self.store_slot(idx_slot);
                self.load_slot(idx_slot);
                let ok_block = self.new_block();
                let end_block = self.new_block();
                // bounds: idx < len (as i64)
                self.load_slot(idx_slot);
                self.lower_slice_value(recv, &recv_ty);
                self.emit(Inst::SliceLen(slice_ty));
                self.emit(Inst::CompareAt {
                    ty: self.cx.table.i64_id(),
                    op: CompareOpV2::Lt,
                    source: span.clone(),
                });
                self.branch(ok_block, end_block);
                self.set_block(ok_block);
                // temp cell with the element
                let tmp = self.new_cell_slot(&elem);
                self.alloc_cell(tmp);
                self.lower_slice_value(recv, &recv_ty);
                self.load_slot(idx_slot);
                self.emit(Inst::SliceGetAt {
                    slice_ty,
                    source: span.clone(),
                });
                self.store_slot(tmp);
                self.addr_of(tmp);
                let opt_ty = self.ty_id(ty);
                self.emit(Inst::MakeTaggedEnum {
                    ty: opt_ty,
                    variant_idx: 0,
                });
                self.store_slot(result);
                self.jump(end_block);
                self.set_block(end_block);
                self.load_slot(result);
            }
            B::VecIter | B::SliceIter => {
                let recv = receiver.expect("iter receiver");
                let recv_ty = self.expr_ty(recv);
                self.lower_slice_value(recv, &recv_ty);
                self.make_slice_iterator(&peel_ty(&recv_ty), span);
            }
            B::SliceSwap => {
                let recv = receiver.expect("swap receiver");
                let recv_ty = self.expr_ty(recv);
                let base = peel_ty(&recv_ty);
                let slice_ty = self.ty_id(&base);
                let elem = match &base {
                    Ty::Slice(e) | Ty::Vec(e) => (**e).clone(),
                    _ => Ty::Infer,
                };
                // tmp = s[i]; s[i] = s[j]; s[j] = tmp
                let tmp = self.new_cell_slot(&elem);
                self.alloc_cell(tmp);
                self.lower_slice_value(recv, &recv_ty);
                self.lower_expr(&args[0]);
                self.emit(Inst::SliceGetAt {
                    slice_ty,
                    source: span.clone(),
                });
                self.store_slot(tmp);
                self.lower_slice_value(recv, &recv_ty);
                self.lower_expr(&args[0]);
                self.lower_slice_value(recv, &recv_ty);
                self.lower_expr(&args[1]);
                self.emit(Inst::SliceGetAt {
                    slice_ty,
                    source: span.clone(),
                });
                self.emit(Inst::SliceSetAt {
                    slice_ty,
                    source: span.clone(),
                });
                self.lower_slice_value(recv, &recv_ty);
                self.lower_expr(&args[1]);
                self.load_slot(tmp);
                self.emit(Inst::SliceSetAt {
                    slice_ty,
                    source: span.clone(),
                });
            }
            B::VecNew => {
                self.emit_zero_value(ty);
            }
            B::VecWithCapacity => {
                let elem = match ty {
                    Ty::Vec(e) => (**e).clone(),
                    _ => Ty::Infer,
                };
                let slice_ty = self.ty_id(&Ty::Vec(Box::new(elem)));
                let cap_ty = self.expr_ty(&args[0]);
                self.lower_expr(&args[0]);
                self.emit_cast(&cap_ty, &Ty::Int(crate::types::IntKind::I64));
                self.emit(Inst::SliceMakeAt {
                    slice_ty,
                    has_cap: false,
                    source: span.clone(),
                });
            }
            B::VecExtend => {
                // Fallback: prelude fn should have handled this; ignore.
                self.lower_expr(receiver.expect("extend receiver"));
                self.lower_expr(&args[0]);
                self.emit(Inst::Drop);
                self.emit(Inst::Drop);
            }
            B::VecAsSlice => {
                self.lower_expr(receiver.expect("as_slice receiver"));
            }
            B::SliceGetMut | B::SliceIsEmpty => {
                self.emit_zero_value(ty);
            }
            _ => unreachable!("vec builtins stay in the vec family"),
        }
    }
}

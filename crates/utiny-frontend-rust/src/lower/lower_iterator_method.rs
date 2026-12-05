use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    // ------------------------------------------------------------------
    // Iterator adapter methods & consumers
    // ------------------------------------------------------------------

    pub(super) fn lower_iterator_method(
        &mut self,
        b: &BuiltinMethod,
        recv: &Expr,
        args: &[Expr],
        span: &SourceSpan,
        ty: &Ty,
    ) {
        use BuiltinMethod as B;
        let recv_iter_ty = self.expr_ty(recv);
        let item = match &recv_iter_ty {
            Ty::Iter { item, .. } => (**item).clone(),
            _ => Ty::Infer,
        };
        match b {
            B::IterNext => {
                self.lower_expr(recv);
                let fty = self.ty_id(&recv_iter_ty);
                self.emit(Inst::CallIndirectAt {
                    func_ty: fty,
                    source: span.clone(),
                });
            }
            B::IterMap
            | B::IterFilter
            | B::IterFilterMap
            | B::IterCopied
            | B::IterTake
            | B::IterSkip
            | B::IterRev
            | B::IterEnumerate
            | B::IterZip => {
                self.lower_adapter(b, recv, args, &item, ty, span);
            }
            B::IterCollect => {
                self.lower_expr(recv);
                self.lower_iter_collect(&item, ty, span);
            }
            B::IterFold => {
                let acc_ty = self.expr_ty(&args[0]);
                let acc_slot = self.new_cell_slot(&acc_ty);
                self.alloc_cell(acc_slot);
                self.lower_expr(&args[0]);
                self.store_slot(acc_slot);
                let iter_slot = self.new_cell_slot(&recv_iter_ty);
                self.alloc_cell(iter_slot);
                self.lower_expr(recv);
                self.store_slot(iter_slot);
                let f_ty = self.expr_ty(&args[1]);
                let f_slot = self.new_cell_slot(&f_ty);
                self.alloc_cell(f_slot);
                self.lower_expr(&args[1]);
                self.store_slot(f_slot);
                self.consumer_loop(iter_slot, &item, span, |fl, head, _end| {
                    let item_slot = fl.new_cell_slot(&item);
                    fl.alloc_cell(item_slot);
                    fl.store_slot(item_slot);
                    fl.load_slot(f_slot);
                    fl.load_slot(acc_slot);
                    fl.load_slot(item_slot);
                    let f_func = fl.ty_id(&f_ty);
                    fl.emit(Inst::CallIndirectAt {
                        func_ty: f_func,
                        source: span.clone(),
                    });
                    fl.store_slot(acc_slot);
                    fl.jump(head);
                });
                self.load_slot(acc_slot);
            }
            B::IterSum | B::IterProduct => {
                let out_ty = ty.clone();
                let acc_slot = self.new_cell_slot(&out_ty);
                self.alloc_cell(acc_slot);
                if matches!(b, B::IterSum) {
                    self.emit_zero_value(&out_ty);
                } else {
                    self.const_int(&out_ty, 1);
                }
                self.store_slot(acc_slot);
                let iter_slot = self.new_cell_slot(&recv_iter_ty);
                self.alloc_cell(iter_slot);
                self.lower_expr(recv);
                self.store_slot(iter_slot);
                let is_sum = matches!(b, B::IterSum);
                self.consumer_loop(iter_slot, &item, span, |fl, head, _end| {
                    let item_slot = fl.new_cell_slot(&item);
                    fl.alloc_cell(item_slot);
                    fl.store_slot(item_slot);
                    fl.load_slot(acc_slot);
                    fl.load_slot(item_slot);
                    fl.emit_numeric_op(if is_sum { BinOp::Add } else { BinOp::Mul }, &out_ty, span);
                    fl.store_slot(acc_slot);
                    fl.jump(head);
                });
                self.load_slot(acc_slot);
            }
            B::IterAny | B::IterAll => {
                let result = self.new_cell_slot(&Ty::Bool);
                self.alloc_cell(result);
                self.const_bool(matches!(b, B::IterAll));
                self.store_slot(result);
                let iter_slot = self.new_cell_slot(&recv_iter_ty);
                self.alloc_cell(iter_slot);
                self.lower_expr(recv);
                self.store_slot(iter_slot);
                let pred_ty = self.expr_ty(&args[0]);
                let pred_slot = self.new_cell_slot(&pred_ty);
                self.alloc_cell(pred_slot);
                self.lower_expr(&args[0]);
                self.store_slot(pred_slot);
                let is_any = matches!(b, B::IterAny);
                self.consumer_loop(iter_slot, &item, span, |fl, head, end| {
                    let item_slot = fl.new_cell_slot(&item);
                    fl.alloc_cell(item_slot);
                    fl.store_slot(item_slot);
                    fl.load_slot(pred_slot);
                    fl.load_slot(item_slot);
                    let pred_func = fl.ty_id(&pred_ty);
                    fl.emit(Inst::CallIndirectAt {
                        func_ty: pred_func,
                        source: span.clone(),
                    });
                    let set_b = fl.new_block();
                    let cont_b = fl.new_block();
                    let join_b = fl.new_block();
                    fl.branch(
                        if is_any { set_b } else { cont_b },
                        if is_any { cont_b } else { set_b },
                    );
                    fl.set_block(set_b);
                    fl.const_bool(is_any);
                    fl.store_slot(result);
                    fl.jump(end);
                    fl.set_block(cont_b);
                    fl.jump(join_b);
                    fl.set_block(join_b);
                    fl.jump(head);
                });
                self.load_slot(result);
            }
            B::IterFind => {
                let result = self.new_cell_slot(ty);
                self.alloc_cell(result);
                self.emit_zero_value(ty);
                self.store_slot(result);
                let iter_slot = self.new_cell_slot(&recv_iter_ty);
                self.alloc_cell(iter_slot);
                self.lower_expr(recv);
                self.store_slot(iter_slot);
                let pred_ty = self.expr_ty(&args[0]);
                let pred_slot = self.new_cell_slot(&pred_ty);
                self.alloc_cell(pred_slot);
                self.lower_expr(&args[0]);
                self.store_slot(pred_slot);
                self.consumer_loop(iter_slot, &item, span, |fl, head, end| {
                    let item_slot = fl.new_cell_slot(&item);
                    fl.alloc_cell(item_slot);
                    fl.store_slot(item_slot);
                    fl.load_slot(pred_slot);
                    fl.addr_of(item_slot);
                    let pred_func = fl.ty_id(&pred_ty);
                    fl.emit(Inst::CallIndirectAt {
                        func_ty: pred_func,
                        source: span.clone(),
                    });
                    let found_b = fl.new_block();
                    let cont_b = fl.new_block();
                    fl.branch(found_b, cont_b);
                    fl.set_block(found_b);
                    fl.load_slot(item_slot);
                    let opt_ty = fl.ty_id(ty);
                    fl.emit(Inst::MakeTaggedEnum {
                        ty: opt_ty,
                        variant_idx: 0,
                    });
                    fl.store_slot(result);
                    fl.jump(end);
                    fl.set_block(cont_b);
                    fl.jump(head);
                });
                self.load_slot(result);
            }
            B::IterPosition => {
                let result = self.new_cell_slot(ty);
                self.alloc_cell(result);
                self.emit_zero_value(ty);
                self.store_slot(result);
                let counter = self.new_cell_slot(&Ty::Int(super::super::types::IntKind::Usize));
                self.alloc_cell(counter);
                self.const_usize(0);
                self.store_slot(counter);
                let iter_slot = self.new_cell_slot(&recv_iter_ty);
                self.alloc_cell(iter_slot);
                self.lower_expr(recv);
                self.store_slot(iter_slot);
                let pred_ty = self.expr_ty(&args[0]);
                let pred_slot = self.new_cell_slot(&pred_ty);
                self.alloc_cell(pred_slot);
                self.lower_expr(&args[0]);
                self.store_slot(pred_slot);
                self.consumer_loop(iter_slot, &item, span, |fl, head, end| {
                    let item_slot = fl.new_cell_slot(&item);
                    fl.alloc_cell(item_slot);
                    fl.store_slot(item_slot);
                    fl.load_slot(pred_slot);
                    fl.load_slot(item_slot);
                    let pred_func = fl.ty_id(&pred_ty);
                    fl.emit(Inst::CallIndirectAt {
                        func_ty: pred_func,
                        source: span.clone(),
                    });
                    let found_b = fl.new_block();
                    let cont_b = fl.new_block();
                    fl.branch(found_b, cont_b);
                    fl.set_block(found_b);
                    fl.load_slot(counter);
                    let opt_ty = fl.ty_id(ty);
                    fl.emit(Inst::MakeTaggedEnum {
                        ty: opt_ty,
                        variant_idx: 0,
                    });
                    fl.store_slot(result);
                    fl.jump(end);
                    fl.set_block(cont_b);
                    fl.load_slot(counter);
                    fl.const_usize(1);
                    fl.emit(Inst::IntOpAt {
                        ty: fl.cx.table.u64_id(),
                        op: IntOp::Add,
                        overflow: utiny_ir::v2::OverflowMode::Wrapping,
                        source: span.clone(),
                    });
                    fl.store_slot(counter);
                    fl.jump(head);
                });
                self.load_slot(result);
            }
            B::IterCount => {
                let counter = self.new_cell_slot(&Ty::Int(super::super::types::IntKind::Usize));
                self.alloc_cell(counter);
                self.const_usize(0);
                self.store_slot(counter);
                let iter_slot = self.new_cell_slot(&recv_iter_ty);
                self.alloc_cell(iter_slot);
                self.lower_expr(recv);
                self.store_slot(iter_slot);
                self.consumer_loop(iter_slot, &item, span, |fl, head, _end| {
                    let item_slot = fl.new_cell_slot(&item);
                    fl.alloc_cell(item_slot);
                    fl.store_slot(item_slot);
                    fl.load_slot(counter);
                    fl.const_usize(1);
                    fl.emit(Inst::IntOpAt {
                        ty: fl.cx.table.u64_id(),
                        op: IntOp::Add,
                        overflow: utiny_ir::v2::OverflowMode::Wrapping,
                        source: span.clone(),
                    });
                    fl.store_slot(counter);
                    fl.jump(head);
                });
                self.load_slot(counter);
                let _ = ty;
            }
            _ => {
                self.emit_zero_value(ty);
            }
        }
    }
}

use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn emit_append_expr(&mut self, expr: &Expr, _target_ty: &GoType) -> Go1Result<()> {
        match &expr.kind {
            ExprKind::BuiltinAppend {
                slice,
                elems,
                slice_ty,
                spread,
            } => {
                let GoType::Slice(elem_ty) = self.env.underlying(slice_ty).clone() else {
                    unreachable!()
                };
                self.emit_expr(slice, slice_ty)?;
                let sir = self.env.intern_ir(slice_ty);
                if *spread {
                    if let Some(src_expr) = elems.first() {
                        let sp = self.span(&src_expr.span);
                        let i64_id = self.env.table.i64_id();
                        let dst_slot = self.new_local(slice_ty, slice.span.clone())?;
                        self.emit(InstructionV2::StoreLocal(dst_slot));
                        let src_ty = src_expr.concrete_ty();
                        let is_str = *self.env.underlying(&src_ty) == GoType::String;
                        let src_slot = self.new_local(&src_ty, src_expr.span.clone())?;
                        self.emit_expr(src_expr, &src_ty)?;
                        self.emit(InstructionV2::StoreLocal(src_slot));
                        let len_slot = self.new_local(&GoType::Int, src_expr.span.clone())?;
                        self.emit(InstructionV2::LoadLocal(src_slot));
                        if is_str {
                            self.emit(InstructionV2::StringLen);
                        } else {
                            self.emit(InstructionV2::SliceLen(sir));
                        }
                        self.emit(InstructionV2::StoreLocal(len_slot));
                        let idx_slot = self.new_local(&GoType::Int, src_expr.span.clone())?;
                        self.emit(InstructionV2::ConstInt {
                            ty: i64_id,
                            bits: 0,
                        });
                        self.emit(InstructionV2::StoreLocal(idx_slot));
                        let head = self.current_block.map(|_| self.new_block());
                        let body_b = self.current_block.map(|_| self.new_block());
                        let done_b = self.current_block.map(|_| self.new_block());
                        self.jump_to(head);
                        self.current_block = head;
                        self.emit(InstructionV2::LoadLocal(idx_slot));
                        self.emit(InstructionV2::LoadLocal(len_slot));
                        self.emit(InstructionV2::CompareAt {
                            ty: i64_id,
                            op: CompareOpV2::Lt,
                            source: sp.clone(),
                        });
                        if let (Some(b), Some(d)) = (body_b, done_b) {
                            self.end_block(TerminatorV2::Branch {
                                if_true: b,
                                if_false: d,
                            });
                        }
                        self.current_block = body_b;
                        self.emit(InstructionV2::LoadLocal(dst_slot));
                        self.emit(InstructionV2::LoadLocal(src_slot));
                        self.emit(InstructionV2::LoadLocal(idx_slot));
                        if is_str {
                            self.emit(InstructionV2::StringIndexAt { source: sp.clone() });
                        } else {
                            self.emit(InstructionV2::SliceGetAt {
                                slice_ty: sir,
                                source: sp.clone(),
                            });
                        }
                        self.emit(InstructionV2::SliceAppendAt {
                            slice_ty: sir,
                            source: sp.clone(),
                        });
                        self.emit(InstructionV2::StoreLocal(dst_slot));
                        self.emit(InstructionV2::LoadLocal(idx_slot));
                        self.emit(InstructionV2::ConstInt {
                            ty: i64_id,
                            bits: 1,
                        });
                        self.emit(InstructionV2::IntOpAt {
                            ty: i64_id,
                            op: IntOp::Add,
                            overflow: OverflowMode::Wrapping,
                            source: sp,
                        });
                        self.emit(InstructionV2::StoreLocal(idx_slot));
                        self.jump_to(head);
                        self.current_block = done_b;
                        self.emit(InstructionV2::LoadLocal(dst_slot));
                    }
                    return Ok(());
                }
                for e in elems {
                    self.emit_expr(e, &elem_ty)?;
                    self.emit(InstructionV2::SliceAppendAt {
                        slice_ty: sir,
                        source: self.span(&e.span),
                    });
                }
                Ok(())
            }
            ExprKind::BuiltinCopy { dst, src, slice_ty } => {
                self.emit_expr(dst, slice_ty)?;
                self.emit_expr(src, slice_ty)?;
                let sir = self.env.intern_ir(slice_ty);
                self.emit(InstructionV2::SliceCopyAt {
                    slice_ty: sir,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

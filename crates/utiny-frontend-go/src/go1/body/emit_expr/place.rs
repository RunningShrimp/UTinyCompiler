use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn emit_place_expr(&mut self, expr: &Expr, target_ty: &GoType) -> Go1Result<()> {
        match &expr.kind {
            ExprKind::Error { .. } => Ok(()),
            ExprKind::Const(val) => {
                let under = self.env.underlying(target_ty).clone();
                self.emit_const(val, &under, &expr.span)?;
                self.emit_wrap_from_underlying(target_ty);
                Ok(())
            }
            ExprKind::Load(slot) => {
                self.emit(InstructionV2::LoadLocal(*slot));
                Ok(())
            }
            ExprKind::LoadCell { slot, ty } => {
                let ptr_ty = GoType::Pointer(Box::new(ty.clone()));
                let ptr_ir = self.env.intern_ir(&ptr_ty);
                self.emit(InstructionV2::LoadLocal(*slot));
                self.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::AddrOf(inner) => match &inner.kind {
                ExprKind::LoadCell { slot, .. } => {
                    self.emit(InstructionV2::LoadLocal(*slot));
                    Ok(())
                }
                ExprKind::PtrField { base_ptr, path } => {
                    let bty = base_ptr.concrete_ty();
                    self.emit_expr(base_ptr, &bty)?;
                    let mut cur_ptr_ty = bty;
                    for &(sid, fidx) in path {
                        let cur_ir = self.env.intern_ir(&cur_ptr_ty);
                        let fty = self.env.structs[sid].fields[fidx].ty.clone();
                        let next_ptr_ty = GoType::Pointer(Box::new(fty));
                        let next_ir = self.env.intern_ir(&next_ptr_ty);
                        self.emit(InstructionV2::FieldPtr {
                            ptr_ty: cur_ir,
                            field_idx: fidx,
                            out_ptr_ty: next_ir,
                        });
                        cur_ptr_ty = next_ptr_ty;
                    }
                    Ok(())
                }
                _ => {
                    // Composite literal address `&Pair{...}` -> heap allocate & store
                    let ity = inner.concrete_ty();
                    let ptr_ty = GoType::Pointer(Box::new(ity.clone()));
                    let ptr_ir = self.env.intern_ir(&ptr_ty);
                    let ptr_slot = self.new_local(&ptr_ty, expr.span.clone())?;
                    self.emit(InstructionV2::HeapAllocAt {
                        ptr_ty: ptr_ir,
                        count_on_stack: false,
                        source: self.span(&expr.span),
                    });
                    self.emit(InstructionV2::StoreLocal(ptr_slot));
                    self.emit(InstructionV2::LoadLocal(ptr_slot));
                    self.emit_expr(inner, &ity)?;
                    self.emit(InstructionV2::StorePtrAt {
                        ptr_ty: ptr_ir,
                        volatile: false,
                        atomic: false,
                        source: self.span(&expr.span),
                    });
                    self.emit(InstructionV2::LoadLocal(ptr_slot));
                    Ok(())
                }
            },
            ExprKind::Deref(inner) => {
                let pty = inner.concrete_ty();
                self.emit_expr(inner, &pty)?;
                let ptr_ir = self.env.intern_ir(&pty);
                self.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::PtrField { base_ptr, path } => {
                let bty = base_ptr.concrete_ty();
                self.emit_expr(base_ptr, &bty)?;
                let mut cur_ptr_ty = bty;
                for &(sid, fidx) in path {
                    let cur_ir = self.env.intern_ir(&cur_ptr_ty);
                    let fty = self.env.structs[sid].fields[fidx].ty.clone();
                    let next_ptr_ty = GoType::Pointer(Box::new(fty));
                    let next_ir = self.env.intern_ir(&next_ptr_ty);
                    self.emit(InstructionV2::FieldPtr {
                        ptr_ty: cur_ir,
                        field_idx: fidx,
                        out_ptr_ty: next_ir,
                    });
                    cur_ptr_ty = next_ptr_ty;
                }
                let final_ir = self.env.intern_ir(&cur_ptr_ty);
                self.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: final_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::Field { base, path } => {
                let base_ty = base.concrete_ty();
                self.emit_expr(base, &base_ty)?;
                self.emit_unwrap_to_underlying(&base_ty);
                for &(sid, fidx) in path {
                    let ir_ty = self.env.structs[sid].ir_id;
                    self.emit(InstructionV2::ProjectField {
                        ty: ir_ty,
                        field_idx: fidx,
                    });
                }
                Ok(())
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

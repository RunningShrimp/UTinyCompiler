use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_aggregate_expr(&mut self, expr: &Expr) -> C11Result<C11Type> {
        match expr {
            Expr::CompoundLiteral(ty, init, span) => {
                if let C11Type::Array(elem, _) = ty {
                    let arr_ptr_ty = C11Type::Pointer {
                        target: Box::new(ty.clone()),
                        quals: Qualifiers::default(),
                    };
                    let arr_ptr_ir = self.env.intern_ir(&arr_ptr_ty);
                    let elem_ptr_ty = C11Type::Pointer {
                        target: elem.clone(),
                        quals: Qualifiers::default(),
                    };
                    let elem_ptr_ir = self.env.intern_ir(&elem_ptr_ty);
                    let cell_slot = self.alloc_slot(&arr_ptr_ty, span.clone())?;
                    self.emit(InstructionV2::StackAllocAt {
                        ptr_ty: arr_ptr_ir,
                        count_on_stack: false,
                        readonly: false,
                        source: self.span(span),
                    });
                    self.emit(InstructionV2::StoreLocal(cell_slot));
                    if init.can_branch() {
                        // The destination pointer must not sit on the IR stack
                        // across a branch in the initializer (the kernel
                        // vma_flags compound literal with TASK_EXEC_BIT).
                        let val_slot = self.alloc_slot(ty, span.clone())?;
                        self.lower_initializer(init, ty, span)?;
                        self.emit(InstructionV2::StoreLocal(val_slot));
                        self.emit(InstructionV2::LoadLocal(cell_slot));
                        self.emit(InstructionV2::LoadLocal(val_slot));
                    } else {
                        self.emit(InstructionV2::LoadLocal(cell_slot));
                        self.lower_initializer(init, ty, span)?;
                    }
                    self.emit(InstructionV2::StorePtrAt {
                        ptr_ty: arr_ptr_ir,
                        volatile: false,
                        atomic: false,
                        source: self.span(span),
                    });
                    self.emit(InstructionV2::LoadLocal(cell_slot));
                    self.emit(InstructionV2::CastAt {
                        from: arr_ptr_ir,
                        to: elem_ptr_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                    Ok(elem_ptr_ty)
                } else {
                    self.lower_initializer(init, ty, span)?;
                    Ok(ty.clone())
                }
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

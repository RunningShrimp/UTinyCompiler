use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Rebuilds a nested field/index assignment by writing each enclosing
    /// aggregate back in reverse order, matching Go value semantics.
    pub(super) fn store_rmw_chain(
        &mut self,
        lhs: &Expr,
        rhs: &Expr,
        root_local: &Local,
        leaf_ty: GoType,
    ) -> Go1Result<()> {
        let mut steps = Vec::new();
        self.collect_lvalue_steps(lhs, &mut steps)?;
        self.emit_expr(rhs, &leaf_ty)?;
        let val_slot = self.new_local(&leaf_ty, rhs.span.clone())?;
        self.emit(InstructionV2::StoreLocal(val_slot));

        let mut containers: Vec<usize> = Vec::with_capacity(steps.len());
        if root_local.is_heap_cell {
            let ptr_ty = GoType::Pointer(Box::new(root_local.ty.clone()));
            let ptr_ir = self.env.intern_ir(&ptr_ty);
            self.emit(InstructionV2::LoadLocal(root_local.slot));
            self.emit(InstructionV2::LoadPtrAt {
                ptr_ty: ptr_ir,
                volatile: false,
                atomic: false,
                source: self.span(&lhs.span),
            });
        } else {
            self.emit(InstructionV2::LoadLocal(root_local.slot));
        }
        let mut cur_slot = self.new_local(&root_local.ty, lhs.span.clone())?;
        self.emit(InstructionV2::StoreLocal(cur_slot));
        containers.push(cur_slot);

        for step in &steps[..steps.len() - 1] {
            self.emit(InstructionV2::LoadLocal(cur_slot));
            let next_ty = match step {
                GoLvalueStep::Field(sid, fidx) => {
                    let ir_ty = self.env.structs[*sid].ir_id;
                    let fty = self.env.structs[*sid].fields[*fidx].ty.clone();
                    self.emit(InstructionV2::ProjectField {
                        ty: ir_ty,
                        field_idx: *fidx,
                    });
                    fty
                }
                GoLvalueStep::Index(aty, idx_slot, ispan) => {
                    let GoType::Array(elem_ty, _) = aty else {
                        unreachable!()
                    };
                    let arr_ir = self.env.intern_ir(aty);
                    self.emit(InstructionV2::LoadLocal(*idx_slot));
                    self.emit(InstructionV2::IndexArrayAt {
                        ty: arr_ir,
                        source: self.span(ispan),
                    });
                    (**elem_ty).clone()
                }
            };
            cur_slot = self.new_local(&next_ty, lhs.span.clone())?;
            self.emit(InstructionV2::StoreLocal(cur_slot));
            containers.push(cur_slot);
        }

        let mut updated_slot = val_slot;
        for (container_slot, step) in containers.into_iter().zip(steps).rev() {
            let new_ty = match step {
                GoLvalueStep::Field(sid, fidx) => {
                    let ir_ty = self.env.structs[sid].ir_id;
                    self.emit(InstructionV2::LoadLocal(container_slot));
                    self.emit(InstructionV2::LoadLocal(updated_slot));
                    self.emit(InstructionV2::SetField {
                        ty: ir_ty,
                        field_idx: fidx,
                    });
                    GoType::Struct(sid)
                }
                GoLvalueStep::Index(aty, idx_slot, ispan) => {
                    let arr_ir = self.env.intern_ir(&aty);
                    self.emit(InstructionV2::LoadLocal(container_slot));
                    self.emit(InstructionV2::LoadLocal(idx_slot));
                    self.emit(InstructionV2::LoadLocal(updated_slot));
                    self.emit(InstructionV2::SetArrayElemAt {
                        ty: arr_ir,
                        source: self.span(&ispan),
                    });
                    aty
                }
            };
            updated_slot = self.new_local(&new_ty, lhs.span.clone())?;
            self.emit(InstructionV2::StoreLocal(updated_slot));
        }
        if root_local.is_heap_cell {
            let ptr_ty = GoType::Pointer(Box::new(root_local.ty.clone()));
            let ptr_ir = self.env.intern_ir(&ptr_ty);
            self.emit(InstructionV2::LoadLocal(root_local.slot));
            self.emit(InstructionV2::LoadLocal(updated_slot));
            self.emit(InstructionV2::StorePtrAt {
                ptr_ty: ptr_ir,
                volatile: false,
                atomic: false,
                source: self.span(&lhs.span),
            });
        } else {
            self.emit(InstructionV2::LoadLocal(updated_slot));
            self.emit(InstructionV2::StoreLocal(root_local.slot));
        }
        Ok(())
    }
}

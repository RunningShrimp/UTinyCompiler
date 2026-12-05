use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn store_lvalue(
        &mut self,
        lhs: &Expr,
        rhs: &Expr,
        root_local: &Local,
    ) -> Go1Result<()> {
        if lhs.is_poisoned() || root_local.ty.is_poisoned() {
            let (root_fp, recorded) = if lhs.is_poisoned() {
                lhs.poison_info()
            } else {
                (root_local.poison_root.clone(), false)
            };
            if !recorded {
                self.record_suppressed(root_fp.as_deref());
            }
            return Ok(());
        }
        if rhs.is_poisoned() {
            let (root_fp, recorded) = rhs.poison_info();
            if !recorded {
                self.record_suppressed(root_fp.as_deref());
            }
            return Ok(());
        }
        let leaf_ty = lhs.concrete_ty();
        match self.check_assignable(
            rhs,
            &leaf_ty,
            Some(&root_local.declaration),
            "E-TYPE-ASSIGN",
        ) {
            Ok(()) => {}
            Err(mut err) if self.in_recovery_mode() => {
                self.enrich_assign_diagnostic(&mut err, rhs, &leaf_ty);
                if let Some((lname, _)) = self.find_local_by_slot(root_local.slot) {
                    err.anchor = Some(format!("fn:{}/assign:{lname}", self.function));
                }
                self.push_diag(err);
                return Ok(());
            }
            Err(mut err) => {
                self.enrich_assign_diagnostic(&mut err, rhs, &leaf_ty);
                return Err(err);
            }
        }
        match &lhs.kind {
            ExprKind::Load(_) => {
                self.emit_expr(rhs, &leaf_ty)?;
                self.emit(InstructionV2::StoreLocal(root_local.slot));
                return Ok(());
            }
            ExprKind::LoadCell { slot, ty } => {
                let ptr_ty = GoType::Pointer(Box::new(ty.clone()));
                let ptr_ir = self.env.intern_ir(&ptr_ty);
                self.emit_expr(rhs, &leaf_ty)?;
                let val_slot = self.new_local(&leaf_ty, rhs.span.clone())?;
                self.emit(InstructionV2::StoreLocal(val_slot));
                self.emit(InstructionV2::LoadLocal(*slot));
                self.emit(InstructionV2::LoadLocal(val_slot));
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(&lhs.span),
                });
                return Ok(());
            }
            ExprKind::PtrField { base_ptr, path } => {
                let base_ty = base_ptr.concrete_ty();
                self.emit_expr(base_ptr, &base_ty)?;
                let mut cur_ptr_ty = base_ty;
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
                let final_ptr_ir = self.env.intern_ir(&cur_ptr_ty);
                let ptr_slot = self.new_local(&cur_ptr_ty, lhs.span.clone())?;
                self.emit(InstructionV2::StoreLocal(ptr_slot));
                self.emit_expr(rhs, &leaf_ty)?;
                let val_slot = self.new_local(&leaf_ty, rhs.span.clone())?;
                self.emit(InstructionV2::StoreLocal(val_slot));
                self.emit(InstructionV2::LoadLocal(ptr_slot));
                self.emit(InstructionV2::LoadLocal(val_slot));
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: final_ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(&lhs.span),
                });
                return Ok(());
            }
            ExprKind::SliceIndex {
                base,
                index,
                slice_ty,
            } => {
                let bty = base.concrete_ty();
                self.emit_expr(base, &bty)?;
                let bunder = self.emit_unwrap_to_underlying(&bty);
                let bslot = self.new_local(&bunder, base.span.clone())?;
                self.emit(InstructionV2::StoreLocal(bslot));
                let idx_ty = index.ty.clone().unwrap_or(GoType::Int);
                self.emit_expr(index, &idx_ty)?;
                let idx_under = self.emit_unwrap_to_underlying(&idx_ty);
                let islot = self.new_local(&idx_under, index.span.clone())?;
                self.emit(InstructionV2::StoreLocal(islot));
                self.emit_expr(rhs, &leaf_ty)?;
                let vslot = self.new_local(&leaf_ty, rhs.span.clone())?;
                self.emit(InstructionV2::StoreLocal(vslot));
                self.emit(InstructionV2::LoadLocal(bslot));
                self.emit(InstructionV2::LoadLocal(islot));
                self.emit(InstructionV2::LoadLocal(vslot));
                let sir = self.env.intern_ir(slice_ty);
                self.emit(InstructionV2::SliceSetAt {
                    slice_ty: sir,
                    source: self.span(&index.span),
                });
                return Ok(());
            }
            ExprKind::Index {
                base,
                index,
                array_ty,
            } if matches!(base.kind, ExprKind::PtrField { .. }) => {
                let ExprKind::PtrField { base_ptr, path } = &base.kind else {
                    unreachable!()
                };
                let bty = base_ptr.concrete_ty();
                self.emit_expr(base_ptr, &bty)?;
                let mut cur_ptr_ty = bty;
                for &(sid, fidx) in path {
                    let fty = self.env.structs[sid].fields[fidx].ty.clone();
                    let next_ptr_ty = GoType::Pointer(Box::new(fty));
                    let cur_ir = self.env.intern_ir(&cur_ptr_ty);
                    let next_ir = self.env.intern_ir(&next_ptr_ty);
                    self.emit(InstructionV2::FieldPtr {
                        ptr_ty: cur_ir,
                        field_idx: fidx,
                        out_ptr_ty: next_ir,
                    });
                    cur_ptr_ty = next_ptr_ty;
                }
                let arr_ptr_slot = self.new_local(&cur_ptr_ty, base.span.clone())?;
                self.emit(InstructionV2::StoreLocal(arr_ptr_slot));
                let idx_ty = index.ty.clone().unwrap_or(GoType::Int);
                self.emit_expr(index, &idx_ty)?;
                self.emit_unwrap_to_underlying(&idx_ty);
                let idx_slot = self.new_local(&idx_ty, index.span.clone())?;
                self.emit(InstructionV2::StoreLocal(idx_slot));
                self.emit_expr(rhs, &leaf_ty)?;
                let val_slot = self.new_local(&leaf_ty, rhs.span.clone())?;
                self.emit(InstructionV2::StoreLocal(val_slot));

                let arr_ptr_ir = self.env.intern_ir(&cur_ptr_ty);
                let arr_ir = self.env.intern_ir(array_ty);
                let sp = self.span(&lhs.span);
                self.emit(InstructionV2::LoadLocal(arr_ptr_slot));
                self.emit(InstructionV2::LoadLocal(arr_ptr_slot));
                self.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: arr_ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: sp.clone(),
                });
                self.emit(InstructionV2::LoadLocal(idx_slot));
                self.emit(InstructionV2::LoadLocal(val_slot));
                self.emit(InstructionV2::SetArrayElemAt {
                    ty: arr_ir,
                    source: self.span(&index.span),
                });
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: arr_ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: sp,
                });
                return Ok(());
            }
            ExprKind::MapIndex { base, key, map_ty } => {
                let bty = base.concrete_ty();
                let GoType::Map(kty, _) = self.env.underlying(map_ty).clone() else {
                    unreachable!()
                };
                self.emit_expr(base, &bty)?;
                self.emit_unwrap_to_underlying(&bty);
                self.emit_expr(key, &kty)?;
                self.emit_expr(rhs, &leaf_ty)?;
                let mir = self.env.intern_ir(map_ty);
                self.emit(InstructionV2::MapSetAt {
                    map_ty: mir,
                    source: self.span(&lhs.span),
                });
                return Ok(());
            }
            _ => {}
        }

        // Decompose nested field/index chain for value-semantics read-modify-write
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

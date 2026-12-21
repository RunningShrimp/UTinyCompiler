use super::*;

mod bitfield;
impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_assignment(
        &mut self,
        lhs: &Expr,
        compound: Option<BinOp>,
        rhs: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        if let Expr::Var(name, _) = lhs {
            if let Some(loc) = self.find_local(name) {
                if loc.ty.is_poisoned() {
                    self.last_poison_root = loc.poison_root;
                    self.record_suppressed_once();
                    return Ok(C11Type::Error);
                }
            }
        }
        if let Some(ty) = self.lower_bitfield_arrow_assignment(lhs, compound, rhs, span)? {
            return Ok(ty);
        }
        // The mem-store lowering takes the address of a deref/arrow lvalue
        // (`&*p` / `&p->field`), which bypasses the load-side deref check in
        // lower_expr access/member lowering. Obvious-null store targets must
        // be reported the same way as obvious-null loads (TEST-CHK-MEM-CONC-01
        // store-target half).
        match lhs {
            Expr::Deref(inner, _) => self.check_null_pointer_deref(inner, &lhs.span())?,
            Expr::Arrow(base, _, _) => self.check_null_pointer_deref(base, &lhs.span())?,
            _ => {}
        }
        let use_mem_store = match lhs {
            Expr::Deref(..) | Expr::Arrow(..) => true,
            Expr::Var(name, _) => self.find_local(name).is_some_and(|l| l.is_stack_cell),
            Expr::Field(base, _, _) => self.lvalue_root_uses_memory(base),
            Expr::Index(base, _, _) => {
                self.lvalue_root_uses_memory(base) || !self.expr_is_array_lvalue(base)
            }
            _ => false,
        };
        if use_mem_store {
            let ptr_ty = self.lower_addr_of(lhs, span)?;
            if ptr_ty.is_poisoned() {
                self.record_suppressed_once();
                return Ok(C11Type::Error);
            }
            let C11Type::Pointer {
                ref target, quals, ..
            } = ptr_ty
            else {
                return Err(c11_error(
                    self.file,
                    lhs.span(),
                    "E-C11-LVALUE",
                    "type_check",
                    "left-hand side of assignment must be a modifiable lvalue",
                ));
            };
            if quals.is_const {
                let mut err = c11_error(
                    self.file,
                    lhs.span(),
                    "E-TYPE-CONST-WRITE",
                    "type_check",
                    "cannot assign to const-qualified lvalue",
                );
                if let Expr::Var(vname, _) = lhs {
                    if let Some(vloc) = self.find_local(vname) {
                        err.related.push(
                            RelatedSpan::new(
                                self.file,
                                vloc.declaration.start,
                                vloc.declaration.end,
                                format!("`const` variable `{vname}` declared here"),
                            )
                            .with_kind("declaration"),
                        );
                    }
                }
                return Err(err);
            }
            let ptr_ir = self.env.intern_ir(&ptr_ty);
            let ptr_slot = self.alloc_slot(&ptr_ty, lhs.span())?;
            self.emit(InstructionV2::StoreLocal(ptr_slot));

            let leaf_ty = (**target).clone();
            if self.i128_mem_store(lhs, compound, rhs, &ptr_ty, ptr_slot, span)? {
                return Ok(leaf_ty);
            }
            if let Some(op) = compound {
                let res_ty = self.lower_binary(op, lhs, rhs, span)?;
                self.emit_implicit_convert(&res_ty, &leaf_ty, span)?;
            } else {
                // The value path's conversion machinery (W9M-1): a null
                // pointer constant (`s.ext = 0`) converts here as it does for
                // a plain local, with the same narrowing check.
                self.lower_expr_converted(rhs, &leaf_ty)?;
            }
            if let Expr::Var(vname, _) = lhs {
                let rhs_is_null =
                    matches!(leaf_ty, C11Type::Pointer { .. }) && self.is_null_ptr_const(rhs);
                let value_fact = if compound.is_none() {
                    self.assigned_value_fact(vname, rhs, &leaf_ty)
                } else {
                    ValueFact::Unknown
                };
                if let Some(lm) = self.find_local_mut(vname) {
                    lm.init = InitState::Initialized;
                    lm.init_guard.clear();
                    lm.write_count += 1;
                    lm.last_write_span = Some(span.clone());
                    lm.definitely_null = rhs_is_null;
                    lm.value_fact = value_fact;
                    lm.null_assign_span = if rhs_is_null { Some(rhs.span()) } else { None };
                }
                self.clear_guard_refs(vname);
                if compound.is_none() {
                    self.record_flag_implication(vname, rhs);
                } else {
                    self.flag_implies.remove(vname);
                }
            }
            let val_slot = self.alloc_slot(&leaf_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(val_slot));
            self.emit(InstructionV2::LoadLocal(ptr_slot));
            self.emit(InstructionV2::LoadLocal(val_slot));
            self.emit(InstructionV2::StorePtrAt {
                ptr_ty: ptr_ir,
                volatile: quals.is_volatile,
                atomic: quals.is_atomic,
                source: self.span(span),
            });
            self.emit(InstructionV2::LoadLocal(val_slot));
            return Ok(leaf_ty);
        }

        let (root_local, steps, leaf_ty) = self.decompose_value_lvalue(lhs)?;
        if root_local.quals.is_const {
            let mut err = c11_error(
                self.file,
                lhs.span(),
                "E-TYPE-CONST-WRITE",
                "type_check",
                "cannot assign to const-qualified variable",
            );
            err.related.push(
                RelatedSpan::new(
                    self.file,
                    root_local.declaration.start,
                    root_local.declaration.end,
                    "`const` variable declared here",
                )
                .with_kind("declaration"),
            );
            return Err(err);
        }
        if let Some(op) = compound {
            let res_ty = self.lower_binary(op, lhs, rhs, span)?;
            self.emit_implicit_convert(&res_ty, &leaf_ty, span)?;
        } else {
            self.lower_expr_converted(rhs, &leaf_ty)?;
        }
        if let Expr::Var(vname, _) = lhs {
            let rhs_is_null =
                matches!(leaf_ty, C11Type::Pointer { .. }) && self.is_null_ptr_const(rhs);
            let value_fact = if compound.is_none() {
                self.assigned_value_fact(vname, rhs, &leaf_ty)
            } else {
                ValueFact::Unknown
            };
            if let Some(lm) = self.find_local_mut(vname) {
                lm.init = InitState::Initialized;
                lm.init_guard.clear();
                lm.write_count += 1;
                lm.last_write_span = Some(span.clone());
                lm.definitely_null = rhs_is_null;
                lm.value_fact = value_fact;
                lm.null_assign_span = if rhs_is_null { Some(rhs.span()) } else { None };
            }
            self.clear_guard_refs(vname);
            if compound.is_none() {
                self.record_flag_implication(vname, rhs);
            } else {
                self.flag_implies.remove(vname);
            }
        }
        let val_slot = self.alloc_slot(&leaf_ty, span.clone())?;
        self.emit(InstructionV2::StoreLocal(val_slot));

        if steps.is_empty() {
            self.emit(InstructionV2::LoadLocal(val_slot));
            self.emit(InstructionV2::StoreLocal(root_local.slot));
            self.emit(InstructionV2::LoadLocal(val_slot));
            return Ok(leaf_ty);
        }

        let mut containers: Vec<usize> = Vec::with_capacity(steps.len());
        self.emit(InstructionV2::LoadLocal(root_local.slot));
        let mut cur_slot = self.alloc_slot(&root_local.ty, span.clone())?;
        self.emit(InstructionV2::StoreLocal(cur_slot));
        containers.push(cur_slot);
        for step in &steps[..steps.len() - 1] {
            self.emit(InstructionV2::LoadLocal(cur_slot));
            let next_ty = match step {
                LvalueStep::Field(sty, fidx) => {
                    let C11Type::Struct(sid) = sty else {
                        unreachable!()
                    };
                    let ir_ty = self.env.structs[*sid].ir_id;
                    let fty = self.env.structs[*sid].fields[*fidx].ty.clone();
                    self.emit(InstructionV2::ProjectField {
                        ty: ir_ty,
                        field_idx: *fidx,
                    });
                    fty
                }
                LvalueStep::UnionField(uty, fidx, uspan) => {
                    let C11Type::Union(uid) = uty else {
                        unreachable!()
                    };
                    let ir_ty = self.env.unions[*uid].ir_id;
                    let fty = self.env.unions[*uid].fields[*fidx].1.clone();
                    self.emit(InstructionV2::ReadUnionFieldAt {
                        ty: ir_ty,
                        field_idx: *fidx,
                        source: self.span(uspan),
                    });
                    fty
                }
                LvalueStep::Index(aty, idx_slot, ispan) => {
                    let C11Type::Array(elem_ty, _) = aty else {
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
            cur_slot = self.alloc_slot(&next_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(cur_slot));
            containers.push(cur_slot);
        }

        let mut updated_slot = val_slot;
        for (container_slot, step) in containers.into_iter().zip(steps).rev() {
            let new_container_ty = match step {
                LvalueStep::Field(sty, fidx) => {
                    let C11Type::Struct(sid) = &sty else {
                        unreachable!()
                    };
                    let ir_ty = self.env.structs[*sid].ir_id;
                    self.emit(InstructionV2::LoadLocal(container_slot));
                    self.emit(InstructionV2::LoadLocal(updated_slot));
                    self.emit(InstructionV2::SetField {
                        ty: ir_ty,
                        field_idx: fidx,
                    });
                    sty
                }
                LvalueStep::UnionField(uty, fidx, uspan) => {
                    let C11Type::Union(uid) = &uty else {
                        unreachable!()
                    };
                    let ir_ty = self.env.unions[*uid].ir_id;
                    self.emit(InstructionV2::LoadLocal(container_slot));
                    self.emit(InstructionV2::LoadLocal(updated_slot));
                    self.emit(InstructionV2::WriteUnionFieldAt {
                        ty: ir_ty,
                        field_idx: fidx,
                        source: self.span(&uspan),
                    });
                    uty
                }
                LvalueStep::Index(aty, idx_slot, ispan) => {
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
            updated_slot = self.alloc_slot(&new_container_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(updated_slot));
        }
        self.emit(InstructionV2::LoadLocal(updated_slot));
        self.emit(InstructionV2::StoreLocal(root_local.slot));
        self.emit(InstructionV2::LoadLocal(val_slot));
        Ok(leaf_ty)
    }
}

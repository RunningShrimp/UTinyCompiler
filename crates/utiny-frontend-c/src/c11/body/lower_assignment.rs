use super::*;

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
        // Support assigning to a struct bit-field via pointer arrow `ptr->bf = val` / `ptr->bf += val`
        if let Expr::Arrow(base, fname, aspan) = lhs {
            let bf_info = match self.infer_generic_ctrl_type(base) {
                Ok(C11Type::Pointer { target, .. }) => match *target {
                    C11Type::Struct(sid) => self
                        .env
                        .resolve_member_path(false, sid, fname)
                        .and_then(|path| {
                            if path.len() == 1 {
                                let (u, aid, fi, ref fty) = path[0];
                                if !u && self.env.structs[aid].fields[fi].bitfield.is_some() {
                                    return Some((aid, fi, fty.clone()));
                                }
                            }
                            None
                        }),
                    _ => None,
                },
                _ => None,
            };
            if let Some((sid, fidx, fty)) = bf_info {
                self.check_null_pointer_deref(base, aspan)?;
                let pty = self.lower_expr_decayed(base)?;
                let C11Type::Pointer { quals, .. } = pty else {
                    unreachable!()
                };
                if quals.is_const {
                    return Err(c11_error(
                        self.file,
                        lhs.span(),
                        "E-TYPE-CONST-WRITE",
                        "type_check",
                        "cannot assign to const-qualified bit-field",
                    ));
                }
                let ptr_ir = self.env.intern_ir(&pty);
                let ptr_slot = self.alloc_slot(&pty, base.span())?;
                self.emit(InstructionV2::StoreLocal(ptr_slot));
                let struct_ir = self.env.structs[sid].ir_id;
                let val_slot = self.alloc_slot(&fty, span.clone())?;
                if let Some(op) = compound {
                    let old_ty = fty.clone();
                    let old_slot = self.alloc_slot(&old_ty, span.clone())?;
                    self.emit(InstructionV2::LoadLocal(ptr_slot));
                    self.emit(InstructionV2::LoadPtrAt {
                        ptr_ty: ptr_ir,
                        volatile: quals.is_volatile,
                        atomic: quals.is_atomic,
                        source: self.span(aspan),
                    });
                    self.emit(InstructionV2::ProjectField {
                        ty: struct_ir,
                        field_idx: fidx,
                    });
                    self.emit(InstructionV2::StoreLocal(old_slot));
                    let rty = self.lower_expr_decayed(rhs)?;
                    let rslot = self.alloc_slot(&rty, rhs.span())?;
                    self.emit(InstructionV2::StoreLocal(rslot));
                    let common = C11Type::usual_arith_conv(&old_ty, &rty, self.env);
                    self.emit(InstructionV2::LoadLocal(old_slot));
                    self.emit_implicit_convert(&old_ty, &common, span)?;
                    self.emit(InstructionV2::LoadLocal(rslot));
                    self.emit_implicit_convert(&rty, &common, &rhs.span())?;
                    let iop = match op {
                        BinOp::Add => IntOp::Add,
                        BinOp::Sub => IntOp::Sub,
                        BinOp::Mul => IntOp::Mul,
                        BinOp::Div => IntOp::Div,
                        BinOp::Rem => IntOp::Rem,
                        BinOp::Shl => IntOp::Shl,
                        BinOp::Shr => IntOp::Shr,
                        BinOp::BitAnd => IntOp::BitAnd,
                        BinOp::BitXor => IntOp::BitXor,
                        BinOp::BitOr => IntOp::BitOr,
                        _ => unreachable!(),
                    };
                    let cir = self.env.intern_ir(&common);
                    let ovf = self.int_overflow(&common);
                    self.emit(InstructionV2::IntOpAt {
                        ty: cir,
                        op: iop,
                        overflow: ovf,
                        source: self.span(span),
                    });
                    self.emit_implicit_convert(&common, &fty, span)?;
                } else {
                    self.lower_expr_converted(rhs, &fty)?;
                }
                self.emit(InstructionV2::StoreLocal(val_slot));
                self.emit(InstructionV2::LoadLocal(ptr_slot));
                self.emit(InstructionV2::LoadLocal(ptr_slot));
                self.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: ptr_ir,
                    volatile: quals.is_volatile,
                    atomic: quals.is_atomic,
                    source: self.span(aspan),
                });
                self.emit(InstructionV2::LoadLocal(val_slot));
                self.emit(InstructionV2::SetField {
                    ty: struct_ir,
                    field_idx: fidx,
                });
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ptr_ir,
                    volatile: quals.is_volatile,
                    atomic: quals.is_atomic,
                    source: self.span(span),
                });
                self.emit(InstructionV2::LoadLocal(val_slot));
                return Ok(fty);
            }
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
            if let Some(op) = compound {
                let res_ty = self.lower_binary(op, lhs, rhs, span)?;
                self.emit_implicit_convert(&res_ty, &leaf_ty, span)?;
            } else {
                let rty = self.lower_expr(rhs)?;
                self.check_implicit_narrowing(rhs, &rty, &leaf_ty, None);
                self.emit_implicit_convert(&rty, &leaf_ty, span)?;
            }
            if let Expr::Var(vname, _) = lhs {
                let rhs_is_null = matches!(leaf_ty, C11Type::Pointer { .. })
                    && (matches!(rhs, Expr::Null(_)) || rhs.const_int_value(self.env) == Some(0));
                if let Some(lm) = self.find_local_mut(vname) {
                    lm.init = InitState::Initialized;
                    lm.write_count += 1;
                    lm.last_write_span = Some(span.clone());
                    lm.definitely_null = rhs_is_null;
                    lm.null_assign_span = if rhs_is_null { Some(rhs.span()) } else { None };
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
            let rhs_is_null = matches!(leaf_ty, C11Type::Pointer { .. })
                && (matches!(rhs, Expr::Null(_)) || rhs.const_int_value(self.env) == Some(0));
            if let Some(lm) = self.find_local_mut(vname) {
                lm.init = InitState::Initialized;
                lm.write_count += 1;
                lm.last_write_span = Some(span.clone());
                lm.definitely_null = rhs_is_null;
                lm.null_assign_span = if rhs_is_null { Some(rhs.span()) } else { None };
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

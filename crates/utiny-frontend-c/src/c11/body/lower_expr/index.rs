use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_index_expr(&mut self, expr: &Expr) -> C11Result<C11Type> {
        match expr {
            Expr::Index(base, idx_expr, span) => {
                let is_vla_or_ptr = if let Expr::Var(name, _) = base.as_ref() {
                    self.find_local(name)
                        .is_some_and(|l| matches!(l.ty, C11Type::Pointer { .. } | C11Type::Vla(_)))
                } else {
                    false
                };
                if is_vla_or_ptr {
                    let elem_ptr = self.lower_addr_of(expr, span)?;
                    let C11Type::Pointer {
                        ref target, quals, ..
                    } = elem_ptr
                    else {
                        unreachable!()
                    };
                    let ptr_ir = self.env.intern_ir(&elem_ptr);
                    self.emit(InstructionV2::LoadPtrAt {
                        ptr_ty: ptr_ir,
                        volatile: quals.is_volatile,
                        atomic: quals.is_atomic,
                        source: self.span(span),
                    });
                    return Ok((**target).clone());
                }

                let base_ty = self.lower_expr(base)?;
                if base_ty.is_poisoned() {
                    self.record_suppressed_once();
                    return Ok(C11Type::Error);
                }
                let unsized_extern = match base.as_ref() {
                    Expr::Var(aname, _) => {
                        self.find_local(aname)
                            .is_some_and(|l| l.is_static_or_global)
                            && self.env.global_unsized_externs.contains(aname)
                    }
                    _ => false,
                };
                match base_ty.clone() {
                    C11Type::Array(elem_ty, len) => {
                        if !unsized_extern {
                            if let Some(cidx) = idx_expr.const_int_value(self.env) {
                                if cidx < 0 || (cidx as u128) >= u128::from(len) {
                                    let mut err = c11_error(
                                        self.file,
                                        idx_expr.span(),
                                        "E-CHECK-ARRAY-BOUNDS",
                                        "type_check",
                                        format!(
                                            "constant index {cidx} out of bounds for array length {len}"
                                        ),
                                    );
                                    if let Expr::Var(aname, _) = base.as_ref() {
                                        if let Some(aloc) = self.find_local(aname) {
                                            err.related.push(
                                                RelatedSpan::new(
                                                    self.file,
                                                    aloc.declaration.start,
                                                    aloc.declaration.end,
                                                    format!(
                                                        "array `{aname}` of length {len} declared here"
                                                    ),
                                                )
                                                .with_kind("declaration"),
                                            );
                                        }
                                    }
                                    return Err(err);
                                }
                            }
                        }
                        let spilled_arr = if self.current.is_some() && idx_expr.can_branch() {
                            let s = self.alloc_slot(&base_ty, base.span())?;
                            self.emit(InstructionV2::StoreLocal(s));
                            Some(s)
                        } else {
                            None
                        };
                        let idx_ty = self.lower_expr(idx_expr)?;
                        if !idx_ty.is_integer() {
                            return Err(c11_error(
                                self.file,
                                idx_expr.span(),
                                "E-TYPE-INDEX",
                                "type_check",
                                "array index must have integer type",
                            ));
                        }
                        if matches!(idx_ty, C11Type::Enum(_)) {
                            let under = self.env.unwrap_enum(&idx_ty).clone();
                            self.emit_unwrap_enum(&idx_ty, &under);
                        }
                        if let Some(aslot) = spilled_arr {
                            let eff_idx_ty = if matches!(idx_ty, C11Type::Enum(_)) {
                                self.env.unwrap_enum(&idx_ty).clone()
                            } else {
                                idx_ty
                            };
                            let islot = self.alloc_slot(&eff_idx_ty, idx_expr.span())?;
                            self.emit(InstructionV2::StoreLocal(islot));
                            self.emit(InstructionV2::LoadLocal(aslot));
                            self.emit(InstructionV2::LoadLocal(islot));
                        }
                        let arr_ir = self.env.intern_ir(&base_ty);
                        self.emit(InstructionV2::IndexArrayAt {
                            ty: arr_ir,
                            source: self.span(&idx_expr.span()),
                        });
                        Ok(*elem_ty)
                    }
                    C11Type::IncompleteArray(elem_ty) => {
                        // W5-B (C11 6.5.2.1/6.7.7p17): the deref of a
                        // pointer-to-incomplete-array keeps the address on
                        // the stack (access.rs), so indexing strides by the
                        // element size with no bound to check — (*pp)[i] is
                        // pp[i].
                        let elem_out = (*elem_ty).clone();
                        let elem_ptr_ty = C11Type::Pointer {
                            target: elem_ty,
                            quals: Qualifiers::default(),
                        };
                        let ptr_ir = self.env.intern_ir(&elem_ptr_ty);
                        let spilled_ptr = if self.current.is_some() && idx_expr.can_branch() {
                            let s = self.alloc_slot(&elem_ptr_ty, base.span())?;
                            self.emit(InstructionV2::StoreLocal(s));
                            Some(s)
                        } else {
                            None
                        };
                        let idx_ty = self.lower_expr(idx_expr)?;
                        if !idx_ty.is_integer() {
                            return Err(c11_error(
                                self.file,
                                idx_expr.span(),
                                "E-TYPE-INDEX",
                                "type_check",
                                "pointer subscript index must be integer",
                            ));
                        }
                        let idx_ty = self.unwrap_index_enum(&idx_ty);
                        if let Some(pslot) = spilled_ptr {
                            let islot = self.alloc_slot(&idx_ty, idx_expr.span())?;
                            self.emit(InstructionV2::StoreLocal(islot));
                            self.emit(InstructionV2::LoadLocal(pslot));
                            self.emit(InstructionV2::LoadLocal(islot));
                        }
                        self.emit(InstructionV2::PtrAddAt {
                            ptr_ty: ptr_ir,
                            source: self.span(&idx_expr.span()),
                        });
                        self.emit(InstructionV2::LoadPtrAt {
                            ptr_ty: ptr_ir,
                            volatile: false,
                            atomic: false,
                            source: self.span(span),
                        });
                        Ok(elem_out)
                    }
                    C11Type::Pointer { target, quals } => {
                        if *target == C11Type::Void {
                            return Err(c11_error(
                                self.file,
                                span.clone(),
                                "E-TYPE-PTR-ARITH",
                                "type_check",
                                "cannot subscript void*",
                            ));
                        }
                        let ptr_ir = self.env.intern_ir(&base_ty);
                        let spilled_ptr = if self.current.is_some() && idx_expr.can_branch() {
                            let s = self.alloc_slot(&base_ty, base.span())?;
                            self.emit(InstructionV2::StoreLocal(s));
                            Some(s)
                        } else {
                            None
                        };
                        let idx_ty = self.lower_expr(idx_expr)?;
                        if !idx_ty.is_integer() {
                            return Err(c11_error(
                                self.file,
                                idx_expr.span(),
                                "E-TYPE-INDEX",
                                "type_check",
                                "pointer subscript index must be integer",
                            ));
                        }
                        let idx_ty = self.unwrap_index_enum(&idx_ty);
                        if let Some(pslot) = spilled_ptr {
                            let islot = self.alloc_slot(&idx_ty, idx_expr.span())?;
                            self.emit(InstructionV2::StoreLocal(islot));
                            self.emit(InstructionV2::LoadLocal(pslot));
                            self.emit(InstructionV2::LoadLocal(islot));
                        }
                        self.emit(InstructionV2::PtrAddAt {
                            ptr_ty: ptr_ir,
                            source: self.span(&idx_expr.span()),
                        });
                        self.emit(InstructionV2::LoadPtrAt {
                            ptr_ty: ptr_ir,
                            volatile: quals.is_volatile,
                            atomic: quals.is_atomic,
                            source: self.span(span),
                        });
                        Ok(*target)
                    }
                    _ => Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-INDEX",
                        "type_check",
                        "subscript requires an array or pointer operand",
                    )),
                }
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

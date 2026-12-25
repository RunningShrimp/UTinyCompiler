use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_addr_of(
        &mut self,
        target_expr: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        match target_expr {
            Expr::Var(name, vspan) => {
                if self.find_local(name).is_none() {
                    // W9-B (C11 6.3.2.1p4): `&f` on a function designator
                    // yields the function's address (`FuncPtr`). Locals
                    // shadow file-scope functions.
                    if let Some(fptr) = self.try_lower_function_value(name)? {
                        return Ok(fptr);
                    }
                }
                let loc = self.lookup_local(name, vspan)?;
                if !self.in_dead_state() {
                    self.invalidate_flow_facts(name);
                    if let Some(lm) = self.find_local_mut(name) {
                        // Taking address of local (e.g. out-param `&x`) initializes & uses it
                        lm.init = InitState::Initialized;
                        lm.read_count += 1;
                        lm.definitely_null = false;
                        lm.value_fact = ValueFact::Unknown;
                    }
                }
                if let Some(facts) = self.facts.as_deref_mut() {
                    facts.local(self.file, vspan, &loc.declaration);
                }
                if !loc.is_stack_cell {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-C11-LVALUE",
                        "type_check",
                        format!("cannot take address of non-addressable local {name}"),
                    ));
                }
                self.emit(InstructionV2::LoadLocal(loc.slot));
                let out_ty = C11Type::Pointer {
                    target: Box::new(loc.ty.clone()),
                    quals: loc.quals,
                };
                let src_ir = self.env.ptr_ir_for(&loc.ty, Qualifiers::default());
                let dst_ir = self.env.intern_ir(&out_ty);
                if src_ir != dst_ir {
                    self.emit(InstructionV2::CastAt {
                        from: src_ir,
                        to: dst_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                }
                Ok(out_ty)
            }
            Expr::Field(base, fname, fspan) => {
                let base_ptr_ty = self.lower_addr_of(base, fspan)?;
                self.lower_field_ptr_from_ptr(&base_ptr_ty, fname, fspan)
            }
            Expr::Arrow(ptr_expr, fname, fspan) => {
                let ptr_ty = self.lower_expr_decayed(ptr_expr)?;
                self.lower_field_ptr_from_ptr(&ptr_ty, fname, fspan)
            }
            Expr::Index(base, idx_expr, ispan) => {
                let (elem_ptr_ty, elem_ptr_ir) = match base.as_ref() {
                    Expr::Var(name, vspan)
                        if self.find_local(name).is_some_and(|l| {
                            matches!(l.ty.strip_aligned(), C11Type::Array(..)) && l.is_stack_cell
                        }) =>
                    {
                        let loc = self.find_local(name).unwrap();
                        let unsized_extern = self.binding_is_file_scope_unsized_extern(name);
                        let C11Type::Array(elem, len) = loc.ty.strip_aligned() else {
                            unreachable!()
                        };
                        if !unsized_extern && self.const_dead == 0 {
                            if let Some(cidx) = idx_expr.const_int_value(self.env) {
                                if cidx < 0 || (cidx as u128) > u128::from(*len) {
                                    let mut err = c11_error(
                                        self.file,
                                        idx_expr.span(),
                                        "E-CHECK-ARRAY-BOUNDS",
                                        "type_check",
                                        format!(
                                            "constant index {cidx} out of bounds for array length {len}"
                                        ),
                                    );
                                    err.related.push(
                                        RelatedSpan::new(
                                            self.file,
                                            loc.declaration.start,
                                            loc.declaration.end,
                                            format!("array `{name}` of length {len} declared here"),
                                        )
                                        .with_kind("declaration"),
                                    );
                                    return Err(err);
                                }
                            }
                        }
                        self.emit(InstructionV2::LoadLocal(loc.slot));
                        let arr_ptr_ir = self.env.ptr_ir_for(&loc.ty, Qualifiers::default());
                        let elem_ptr_ty = C11Type::Pointer {
                            target: elem.clone(),
                            quals: loc.quals,
                        };
                        let elem_ptr_ir = self.env.intern_ir(&elem_ptr_ty);
                        self.emit(InstructionV2::CastAt {
                            from: arr_ptr_ir,
                            to: elem_ptr_ir,
                            mode: CastMode::PtrToPtr,
                            source: self.span(vspan),
                        });
                        (elem_ptr_ty, elem_ptr_ir)
                    }
                    Expr::Field(..) | Expr::Arrow(..) | Expr::Index(..) | Expr::Deref(..)
                        if self.asm_input_lvalue(base.as_ref())? =>
                    {
                        let bspan = base.span();
                        let bptr = self.lower_addr_of(base, &bspan)?;
                        let bptr_ir = self.env.intern_ir(&bptr);
                        match bptr {
                            C11Type::Pointer { target, quals: pq } => {
                                match target.strip_aligned() {
                                    C11Type::Array(elem, _) => {
                                        let elem_ptr_ty = C11Type::Pointer {
                                            target: elem.clone(),
                                            quals: pq,
                                        };
                                        let elem_ptr_ir = self.env.intern_ir(&elem_ptr_ty);
                                        self.emit(InstructionV2::CastAt {
                                            from: bptr_ir,
                                            to: elem_ptr_ir,
                                            mode: CastMode::PtrToPtr,
                                            source: self.span(&bspan),
                                        });
                                        (elem_ptr_ty, elem_ptr_ir)
                                    }
                                    C11Type::Pointer {
                                        target: inner,
                                        quals: iq,
                                    } => {
                                        self.emit(InstructionV2::LoadPtrAt {
                                            ptr_ty: bptr_ir,
                                            volatile: pq.is_volatile,
                                            atomic: pq.is_atomic,
                                            source: self.span(&bspan),
                                        });
                                        let pty = C11Type::Pointer {
                                            target: inner.clone(),
                                            quals: *iq,
                                        };
                                        let ir = self.env.intern_ir(&pty);
                                        (pty, ir)
                                    }
                                    _ => {
                                        return Err(c11_error(
                                            self.file,
                                            ispan.clone(),
                                            "E-TYPE-INDEX",
                                            "type_check",
                                            "cannot take address of non-addressable subscript",
                                        ));
                                    }
                                }
                            }
                            _ => {
                                return Err(c11_error(
                                    self.file,
                                    ispan.clone(),
                                    "E-TYPE-INDEX",
                                    "type_check",
                                    "cannot take address of non-addressable subscript",
                                ));
                            }
                        }
                    }
                    _ => {
                        if self.index_base_is_array_value(base)? {
                            self.lower_array_value_subscript_addr(base, idx_expr)?
                        } else {
                            let bty = self.lower_expr(base)?;
                            match bty {
                                C11Type::Pointer { target, quals } => {
                                    // W5-B (C11 6.7.7p17): a subscript of a
                                    // pointer-to-incomplete-array is the element
                                    // itself (pp[i] has the element type, one
                                    // stride, no bounds).
                                    let target = match *target {
                                        C11Type::IncompleteArray(elem) => elem,
                                        other => Box::new(other),
                                    };
                                    let pty = C11Type::Pointer { target, quals };
                                    let pir = self.env.intern_ir(&pty);
                                    (pty, pir)
                                }
                                C11Type::Vla(elem) => {
                                    let pty = C11Type::Pointer {
                                        target: elem,
                                        quals: Qualifiers::default(),
                                    };
                                    let pir = self.env.intern_ir(&pty);
                                    (pty, pir)
                                }
                                _ => {
                                    return Err(c11_error(
                                        self.file,
                                        ispan.clone(),
                                        "E-TYPE-INDEX",
                                        "type_check",
                                        "cannot take address of non-addressable subscript",
                                    ));
                                }
                            }
                        }
                    }
                };
                let spilled_base = if self.current.is_some() && idx_expr.can_branch() {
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
                        "array index must be integer",
                    ));
                }
                let idx_ty = self.normalize_index_type(&idx_ty, &idx_expr.span())?;
                if let Some(bs) = spilled_base {
                    let islot = self.alloc_slot(&idx_ty, idx_expr.span())?;
                    self.emit(InstructionV2::StoreLocal(islot));
                    self.emit(InstructionV2::LoadLocal(bs));
                    self.emit(InstructionV2::LoadLocal(islot));
                }
                self.reject_i128_elem_ptr(&elem_ptr_ty, &idx_expr.span())?;
                self.emit(InstructionV2::PtrAddAt {
                    ptr_ty: elem_ptr_ir,
                    source: self.span(&idx_expr.span()),
                });
                Ok(elem_ptr_ty)
            }
            Expr::Deref(inner, _) => self.lower_expr_decayed(inner),
            // C11 6.5.2.5p5: a compound literal is an lvalue, so `&` yields a
            // pointer to the literal itself (W9L-B3: `&(struct path){…}` as a
            // call argument). Its value goes into a cell of its own, so writes
            // through the pointer reach it. An array literal already owns
            // storage (its value is the element pointer) and only needs the
            // pointer-to-array type.
            Expr::CompoundLiteral(ty, _, cspan) => {
                let ptr_ty = C11Type::Pointer {
                    target: Box::new(ty.clone()),
                    quals: Qualifiers::default(),
                };
                let ptr_ir = self.env.intern_ir(&ptr_ty);
                if matches!(ty, C11Type::Array(..)) {
                    let elem_ptr_ty = self.lower_expr(target_expr)?;
                    let elem_ptr_ir = self.env.intern_ir(&elem_ptr_ty);
                    self.emit(InstructionV2::CastAt {
                        from: elem_ptr_ir,
                        to: ptr_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(cspan),
                    });
                    return Ok(ptr_ty);
                }
                let cell_slot = self.alloc_slot(&ptr_ty, cspan.clone())?;
                self.emit(InstructionV2::StackAllocAt {
                    ptr_ty: ptr_ir,
                    count_on_stack: false,
                    readonly: false,
                    source: self.span(cspan),
                });
                self.emit(InstructionV2::StoreLocal(cell_slot));
                self.emit(InstructionV2::LoadLocal(cell_slot));
                self.lower_expr(target_expr)?;
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(cspan),
                });
                self.emit(InstructionV2::LoadLocal(cell_slot));
                Ok(ptr_ty)
            }
            _ => self.lower_unhandled_addr_of(target_expr, span),
        }
    }
}

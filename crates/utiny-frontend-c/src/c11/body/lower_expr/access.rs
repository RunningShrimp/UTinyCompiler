use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_access_expr(&mut self, expr: &Expr) -> C11Result<C11Type> {
        match expr {
            Expr::Var(name, span) => {
                if let Some((ty, val)) = self.enum_const_resolves(name) {
                    let ir_ty = self.env.intern_ir(&ty);
                    self.emit(InstructionV2::ConstInt {
                        ty: ir_ty,
                        bits: val as u64,
                    });
                    return Ok(ty);
                }
                if let Some(local) = self.find_local(name) {
                    if let Some(facts) = self.facts.as_deref_mut() {
                        facts.local(self.file, span, &local.declaration);
                    }
                    if local.ty.is_poisoned() {
                        self.last_poison_root = local.poison_root.clone();
                        return Ok(C11Type::Error);
                    }
                    if let Some(lm) = self.find_local_mut(name) {
                        lm.read_count += 1;
                    }
                    let loop_carried = local.init != InitState::Initialized
                        && !local.is_static_or_global
                        && self.loop_carried_read_ok(name, &local, span.start);
                    let guarded = loop_carried
                        || (local.init == InitState::MaybeInit
                            && (self.addressed.contains(name)
                                || local.init_guard.iter().any(|g| self.guard_active(g))));
                    if !self.in_dead_state()
                        && !guarded
                        && local.init != InitState::Initialized
                        && !local.is_static_or_global
                    {
                        let msg = if local.init == InitState::MaybeInit {
                            format!("variable `{name}` may be uninitialized when used here")
                        } else {
                            format!("use of uninitialized local variable `{name}`")
                        };
                        let mut err = c11_error(
                            self.file,
                            span.clone(),
                            "E-CHECK-UNINIT-READ",
                            "type_check",
                            msg,
                        );
                        err.anchor = Some(format!("fn:{}/uninit:{name}", self.function));
                        err.related.push(
                            RelatedSpan::new(
                                self.file,
                                local.declaration.start,
                                local.declaration.end,
                                format!("variable `{name}` declared without initializer here"),
                            )
                            .with_kind("declaration"),
                        );
                        if let Some(bsp) = &local.uninit_branch_span {
                            err.related.push(
                                RelatedSpan::new(
                                    self.file,
                                    bsp.start,
                                    bsp.end,
                                    "branch does not initialize variable on all paths",
                                )
                                .with_kind("branch"),
                            );
                        }
                        if let Some(lm) = self.find_local_mut(name) {
                            lm.init = InitState::Initialized;
                        }
                        if self.in_recovery_mode() {
                            self.push_diag(err);
                        } else {
                            return Err(err);
                        }
                    }
                    if local.is_stack_cell {
                        // r18-c25: a block-scope `extern T arr[]` binds an
                        // incomplete-array cell whose slot carries the
                        // element-address carrier (W5-B `intern_ir` collapse).
                        // Its value context decays to `T *` (C11 6.3.2.1p3):
                        // expose the slot address, don't load an element/aggregate.
                        if let C11Type::IncompleteArray(elem) = local.ty.strip_aligned() {
                            self.emit(InstructionV2::LoadLocal(local.slot));
                            let cell_ir = self.env.ptr_ir_for(&local.ty, Qualifiers::default());
                            let elem_ptr_ty = C11Type::Pointer {
                                target: elem.clone(),
                                quals: local.quals,
                            };
                            let elem_ptr_ir = self.env.intern_ir(&elem_ptr_ty);
                            if cell_ir != elem_ptr_ir {
                                self.emit(InstructionV2::CastAt {
                                    from: cell_ir,
                                    to: elem_ptr_ir,
                                    mode: CastMode::PtrToPtr,
                                    source: self.span(span),
                                });
                            }
                            return Ok(elem_ptr_ty);
                        }
                        self.emit(InstructionV2::LoadLocal(local.slot));
                        let ptr_ir = self.env.ptr_ir_for(&local.ty, Qualifiers::default());
                        self.emit(InstructionV2::LoadPtrAt {
                            ptr_ty: ptr_ir,
                            volatile: local.quals.is_volatile,
                            atomic: local.quals.is_atomic,
                            source: self.span(span),
                        });
                    } else {
                        self.emit(InstructionV2::LoadLocal(local.slot));
                    }
                    return Ok(local.ty);
                }
                if let Some((ty, val)) = self.env.constexpr_vals.get(name).cloned() {
                    let ir_ty = self.env.intern_ir(&ty);
                    self.emit(InstructionV2::ConstInt {
                        ty: ir_ty,
                        bits: val as u64,
                    });
                    return Ok(ty);
                }
                if let Some(sig) = self.visible.get(name.as_str()) {
                    if let Some(&fidx) = self
                        .symbols
                        .indices
                        .get(name)
                        .or_else(|| self.symbols.extern_thunks.and_then(|t| t.get(name)))
                    {
                        let fptr = C11Type::FuncPtr {
                            params: sig.params.clone(),
                            return_type: Box::new(sig.return_type.clone()),
                            is_variadic: sig.is_variadic,
                        };
                        let ir_ty = self.env.intern_ir(&fptr);
                        self.emit(InstructionV2::ConstFunc {
                            ty: ir_ty,
                            function: fidx,
                        });
                        return Ok(fptr);
                    }
                }
                let mut err = c11_error(
                    self.file,
                    span.clone(),
                    "E-C11-DECLARATION",
                    "type_check",
                    format!("unknown identifier {name}"),
                );
                err.anchor = Some(format!("fn:{}/ident:{name}", self.function));
                self.attach_ident_typo_help(name, &mut err);
                if self.in_recovery_mode() {
                    let fp = self.push_diag(err);
                    self.last_poison_root = Some(fp);
                    self.cascade_recorded_in_expr = true;
                    return Ok(C11Type::Error);
                }
                Err(err)
            }
            Expr::AddrOf(inner, span) => self.lower_addr_of(inner, span),
            Expr::Deref(inner, span) => {
                self.check_null_pointer_deref(inner, span)?;
                let pty = self.lower_expr_decayed(inner)?;
                if pty.is_poisoned() {
                    self.record_suppressed_once();
                    return Ok(C11Type::Error);
                }
                match pty {
                    C11Type::Pointer { ref target, quals } => {
                        if **target == C11Type::Void {
                            return Err(c11_error(
                                self.file,
                                span.clone(),
                                "E-TYPE-INCOMPLETE",
                                "type_check",
                                "cannot dereference void*",
                            ));
                        }
                        if matches!(**target, C11Type::IncompleteArray(_)) {
                            // W5-B (C11 6.5.2.1: (*pp)[i] is pp[i]): the deref
                            // of a pointer-to-incomplete-array stays an
                            // address — keep the pointer value on the stack
                            // instead of loading an unsized aggregate; the
                            // Index lowering consumes it (lower_expr/index.rs).
                            return Ok((**target).clone());
                        }
                        // W9M-3: the value of `*p` needs the record body
                        // (C11 6.5.3.2p4); while the record is incomplete only
                        // its address is knowable (`&*p` takes the other path).
                        let incomplete_record = match **target {
                            C11Type::Struct(idx) => !self.env.structs[idx].complete,
                            C11Type::Union(idx) => !self.env.unions[idx].complete,
                            _ => false,
                        };
                        if incomplete_record {
                            return Err(c11_error(
                                self.file,
                                span.clone(),
                                "E-TYPE-INCOMPLETE",
                                "type_check",
                                "cannot read through a pointer to an incomplete record",
                            ));
                        }
                        let ptr_ir = self.env.intern_ir(&pty);
                        self.emit(InstructionV2::LoadPtrAt {
                            ptr_ty: ptr_ir,
                            volatile: quals.is_volatile,
                            atomic: quals.is_atomic,
                            source: self.span(span),
                        });
                        Ok((**target).clone())
                    }
                    C11Type::FuncPtr { .. } => Ok(pty),
                    _ => Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "cannot dereference non-pointer type",
                    )),
                }
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

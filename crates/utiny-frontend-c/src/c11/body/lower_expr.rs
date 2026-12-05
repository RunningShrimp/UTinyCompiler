use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_expr(&mut self, expr: &Expr) -> C11Result<C11Type> {
        match expr {
            Expr::IntLit(ty, bits, _) => {
                let ir_ty = self.env.intern_ir(ty);
                self.emit(InstructionV2::ConstInt {
                    ty: ir_ty,
                    bits: *bits,
                });
                Ok(ty.clone())
            }
            Expr::FloatLit(ty, bits, is_imag, _) => {
                let ir_ty = self.env.intern_ir(ty);
                if *is_imag {
                    self.emit(InstructionV2::ConstComplex {
                        ty: ir_ty,
                        re_bits: 0,
                        im_bits: *bits,
                    });
                } else {
                    self.emit(InstructionV2::ConstFloat {
                        ty: ir_ty,
                        bits: *bits,
                    });
                }
                Ok(ty.clone())
            }
            Expr::StringLit(bytes, span) => {
                let total_len = bytes.len() + 1;
                let arr_ty = C11Type::Array(Box::new(C11Type::Char), total_len as u64);
                let arr_ir = self.env.intern_ir(&arr_ty);
                let arr_ptr_ty = C11Type::Pointer {
                    target: Box::new(arr_ty),
                    quals: Qualifiers::default(),
                };
                let arr_ptr_ir = self.env.intern_ir(&arr_ptr_ty);
                let const_char_ptr = C11Type::Pointer {
                    target: Box::new(C11Type::Char),
                    quals: Qualifiers {
                        is_const: true,
                        ..Qualifiers::default()
                    },
                };
                let const_char_ptr_ir = self.env.intern_ir(&const_char_ptr);
                let char_ir = self.env.intern_ir(&C11Type::Char);
                let cell_slot = self.alloc_slot(&arr_ptr_ty, span.clone())?;
                self.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: arr_ptr_ir,
                    count_on_stack: false,
                    source: self.span(span),
                });
                self.emit(InstructionV2::StoreLocal(cell_slot));
                self.emit(InstructionV2::LoadLocal(cell_slot));
                for &b in bytes.iter().chain(std::iter::once(&0u8)) {
                    self.emit(InstructionV2::ConstInt {
                        ty: char_ir,
                        bits: (b as i8) as u64,
                    });
                }
                self.emit(InstructionV2::MakeArray {
                    ty: arr_ir,
                    len: total_len as u64,
                });
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: arr_ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(span),
                });
                self.emit(InstructionV2::LoadLocal(cell_slot));
                self.emit(InstructionV2::MarkReadonly { ptr_ty: arr_ptr_ir });
                self.emit(InstructionV2::LoadLocal(cell_slot));
                self.emit(InstructionV2::CastAt {
                    from: arr_ptr_ir,
                    to: const_char_ptr_ir,
                    mode: CastMode::PtrToPtr,
                    source: self.span(span),
                });
                Ok(const_char_ptr)
            }
            Expr::BoolLit(b, _) => {
                self.emit(InstructionV2::ConstBool(*b));
                Ok(C11Type::Bool)
            }
            Expr::Nullptr(_) => {
                let ir = self.env.intern_ir(&C11Type::Nullptr);
                self.emit(InstructionV2::ConstNull(ir));
                Ok(C11Type::Nullptr)
            }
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
                    self.emit(InstructionV2::LoadLocal(cell_slot));
                    self.lower_initializer(init, ty, span)?;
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
            Expr::Generic { ctrl, assocs, span } => {
                let ctrl_ty = self.infer_generic_ctrl_type(ctrl)?;
                let mut matched: Option<&Expr> = None;
                let mut default_expr: Option<&Expr> = None;
                for (opt_ty, aexpr) in assocs {
                    match opt_ty {
                        None => default_expr = Some(aexpr),
                        Some(cand) => {
                            if c11_types_compatible(&ctrl_ty, cand, self.env) {
                                matched = Some(aexpr);
                                break;
                            }
                        }
                    }
                }
                let Some(chosen) = matched.or(default_expr) else {
                    let cname = self.env.display_name(&ctrl_ty);
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-C11-GENERIC-NO-MATCH",
                        "type_check",
                        format!(
                            "controlling expression type `{cname}` has no matching `_Generic` association"
                        ),
                    ));
                };
                self.lower_expr(chosen)
            }
            Expr::Null(_) => {
                let void_ptr = C11Type::Pointer {
                    target: Box::new(C11Type::Void),
                    quals: Qualifiers::default(),
                };
                let ir = self.env.intern_ir(&void_ptr);
                self.emit(InstructionV2::ConstNull(ir));
                Ok(void_ptr)
            }
            Expr::SizeofType(ty, span) => {
                let Some((sz, _)) = self.env.size_and_align(ty) else {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-INCOMPLETE",
                        "type_check",
                        "cannot apply sizeof to incomplete type",
                    ));
                };
                let u64_id = self.env.table.u64_id();
                self.emit(InstructionV2::ConstInt {
                    ty: u64_id,
                    bits: sz,
                });
                Ok(C11Type::ULong)
            }
            Expr::SizeofValue(inner, span) => {
                let sz = self.eval_sizeof_expr(inner, span)?;
                let u64_id = self.env.table.u64_id();
                self.emit(InstructionV2::ConstInt {
                    ty: u64_id,
                    bits: sz,
                });
                Ok(C11Type::ULong)
            }
            Expr::AlignofType(ty, span) => {
                let Some((_, al)) = self.env.size_and_align(ty) else {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-INCOMPLETE",
                        "type_check",
                        "cannot apply _Alignof to incomplete type",
                    ));
                };
                let u64_id = self.env.table.u64_id();
                self.emit(InstructionV2::ConstInt {
                    ty: u64_id,
                    bits: al,
                });
                Ok(C11Type::ULong)
            }
            Expr::Var(name, span) => {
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
                    if local.init != InitState::Initialized && !local.is_static_or_global {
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
                if let Some((ty, val)) = self
                    .env
                    .enum_consts
                    .get(name)
                    .or_else(|| self.env.constexpr_vals.get(name))
                    .cloned()
                {
                    let ir_ty = self.env.intern_ir(&ty);
                    self.emit(InstructionV2::ConstInt {
                        ty: ir_ty,
                        bits: val as u64,
                    });
                    return Ok(ty);
                }
                if let Some(sig) = self.visible.get(name) {
                    if let Some(&fidx) = self
                        .symbols
                        .indices
                        .get(name)
                        .or_else(|| self.symbols.extern_thunks.and_then(|t| t.get(name)))
                    {
                        let fptr = C11Type::FuncPtr {
                            params: sig.params.clone(),
                            return_type: Box::new(sig.return_type.clone()),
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
            Expr::Arrow(base, fname, span) => {
                self.check_null_pointer_deref(base, span)?;
                // ISO C11 §6.7.2.1p18: flexible array member `ptr->flex` decays to `elem_ty *` at `(uint8_t*)ptr + flex_off`
                let flex_info = match self.infer_generic_ctrl_type(base) {
                    Ok(C11Type::Pointer { target, .. }) => match *target {
                        C11Type::Struct(sid) => self.env.structs[sid]
                            .flex_member
                            .as_ref()
                            .filter(|(n, _, _)| n == fname)
                            .map(|(_, elem_ty, off)| (elem_ty.clone(), *off)),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some((elem_ty, flex_off)) = flex_info {
                    let pty = self.lower_expr_decayed(base)?;
                    let C11Type::Pointer { quals, .. } = pty else {
                        unreachable!()
                    };
                    let src_ir = self.env.intern_ir(&pty);
                    let byte_ptr_ty = C11Type::Pointer {
                        target: Box::new(C11Type::UChar),
                        quals,
                    };
                    let byte_ptr_ir = self.env.intern_ir(&byte_ptr_ty);
                    let out_ptr_ty = C11Type::Pointer {
                        target: Box::new(elem_ty),
                        quals,
                    };
                    let out_ptr_ir = self.env.intern_ir(&out_ptr_ty);
                    let i64_id = self.env.table.i64_id();
                    self.emit(InstructionV2::CastAt {
                        from: src_ir,
                        to: byte_ptr_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                    if flex_off > 0 {
                        self.emit(InstructionV2::ConstInt {
                            ty: i64_id,
                            bits: flex_off,
                        });
                        self.emit(InstructionV2::PtrAddAt {
                            ptr_ty: byte_ptr_ir,
                            source: self.span(span),
                        });
                    }
                    self.emit(InstructionV2::CastAt {
                        from: byte_ptr_ir,
                        to: out_ptr_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                    return Ok(out_ptr_ty);
                }
                // Check if target field is a bitfield (cannot take FieldPtr; load struct + ProjectField instead!)
                let is_bf = match self.infer_generic_ctrl_type(base) {
                    Ok(C11Type::Pointer { target, .. }) => match *target {
                        C11Type::Struct(sid) => self
                            .env
                            .resolve_member_path(false, sid, fname)
                            .and_then(|p| {
                                p.last().map(|(u, aid, fi, _)| {
                                    !*u && self.env.structs[*aid].fields[*fi].bitfield.is_some()
                                })
                            })
                            .unwrap_or(false),
                        _ => false,
                    },
                    _ => false,
                };
                if is_bf {
                    let pty = self.lower_expr_decayed(base)?;
                    let C11Type::Pointer {
                        ref target, quals, ..
                    } = pty
                    else {
                        return Err(c11_error(
                            self.file,
                            span.clone(),
                            "E-TYPE-UNKNOWN-FIELD",
                            "type_check",
                            "arrow operator '->' requires pointer to struct or union",
                        ));
                    };
                    let C11Type::Struct(sid) = **target else {
                        unreachable!()
                    };
                    let ptr_ir = self.env.intern_ir(&pty);
                    self.emit(InstructionV2::LoadPtrAt {
                        ptr_ty: ptr_ir,
                        volatile: quals.is_volatile,
                        atomic: quals.is_atomic,
                        source: self.span(span),
                    });
                    let path = self
                        .env
                        .resolve_member_path(false, sid, fname)
                        .expect("bitfield path");
                    let mut cur_ty = (**target).clone();
                    for (step_u, step_aid, fidx, fty) in path {
                        if !step_u {
                            let ir_ty = self.env.structs[step_aid].ir_id;
                            self.emit(InstructionV2::ProjectField {
                                ty: ir_ty,
                                field_idx: fidx,
                            });
                        } else {
                            let ir_ty = self.env.unions[step_aid].ir_id;
                            self.emit(InstructionV2::ReadUnionFieldAt {
                                ty: ir_ty,
                                field_idx: fidx,
                                source: self.span(span),
                            });
                        }
                        cur_ty = fty;
                    }
                    return Ok(cur_ty);
                }
                let fptr_ty = self.lower_addr_of(expr, span)?;
                let C11Type::Pointer {
                    ref target, quals, ..
                } = fptr_ty
                else {
                    unreachable!()
                };
                let fptr_ir = self.env.intern_ir(&fptr_ty);
                self.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: fptr_ir,
                    volatile: quals.is_volatile,
                    atomic: quals.is_atomic,
                    source: self.span(span),
                });
                Ok((**target).clone())
            }
            Expr::Field(base, fname, span) => {
                if let Expr::Var(vname, _) = base.as_ref() {
                    if let Some(loc) = self.find_local(vname) {
                        if loc.is_stack_cell && matches!(loc.ty, C11Type::Union(_)) {
                            let fptr_ty = self.lower_addr_of(expr, span)?;
                            let C11Type::Pointer { ref target, .. } = fptr_ty else {
                                unreachable!()
                            };
                            let fptr_ir = self.env.intern_ir(&fptr_ty);
                            self.emit(InstructionV2::LoadPtrAt {
                                ptr_ty: fptr_ir,
                                volatile: false,
                                atomic: false,
                                source: self.span(span),
                            });
                            return Ok((**target).clone());
                        }
                    }
                }
                let base_ty = self.lower_expr(base)?;
                if base_ty.is_poisoned() {
                    self.record_suppressed_once();
                    return Ok(C11Type::Error);
                }
                match base_ty {
                    C11Type::Struct(sid) => {
                        let sname = self.env.structs[sid].name.clone();
                        let Some(path) = self.env.resolve_member_path(false, sid, fname) else {
                            return Err(c11_error(
                                self.file,
                                span.clone(),
                                "E-TYPE-UNKNOWN-FIELD",
                                "type_check",
                                format!("struct {sname} has no field {fname}"),
                            ));
                        };
                        let mut cur_ty = base_ty;
                        for (step_is_union, step_agg_id, fidx, fty) in path {
                            if !step_is_union {
                                let ir_ty = self.env.structs[step_agg_id].ir_id;
                                self.emit(InstructionV2::ProjectField {
                                    ty: ir_ty,
                                    field_idx: fidx,
                                });
                            } else {
                                let ir_ty = self.env.unions[step_agg_id].ir_id;
                                self.emit(InstructionV2::ReadUnionFieldAt {
                                    ty: ir_ty,
                                    field_idx: fidx,
                                    source: self.span(span),
                                });
                            }
                            cur_ty = fty;
                        }
                        Ok(cur_ty)
                    }
                    C11Type::Union(uid) => {
                        let uname = self.env.unions[uid].name.clone();
                        let Some(path) = self.env.resolve_member_path(true, uid, fname) else {
                            return Err(c11_error(
                                self.file,
                                span.clone(),
                                "E-TYPE-UNKNOWN-FIELD",
                                "type_check",
                                format!("union {uname} has no field {fname}"),
                            ));
                        };
                        let mut cur_ty = base_ty;
                        for (step_is_union, step_agg_id, fidx, fty) in path {
                            if !step_is_union {
                                let ir_ty = self.env.structs[step_agg_id].ir_id;
                                self.emit(InstructionV2::ProjectField {
                                    ty: ir_ty,
                                    field_idx: fidx,
                                });
                            } else {
                                let ir_ty = self.env.unions[step_agg_id].ir_id;
                                self.emit(InstructionV2::ReadUnionFieldAt {
                                    ty: ir_ty,
                                    field_idx: fidx,
                                    source: self.span(span),
                                });
                            }
                            cur_ty = fty;
                        }
                        Ok(cur_ty)
                    }
                    _ => Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-UNKNOWN-FIELD",
                        "type_check",
                        format!("cannot access field {fname} on non-struct/union type"),
                    )),
                }
            }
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
                match base_ty.clone() {
                    C11Type::Array(elem_ty, len) => {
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
            Expr::Cast(target, inner, span) => {
                if matches!(target, C11Type::Pointer { .. } | C11Type::FuncPtr { .. })
                    && inner.const_int_value(self.env) == Some(0)
                {
                    let tir = self.env.intern_ir(target);
                    self.emit(InstructionV2::ConstNull(tir));
                    return Ok(target.clone());
                }
                if matches!(target, C11Type::Pointer { .. }) && self.expr_is_array_lvalue(inner) {
                    let ispan = inner.span();
                    let addr_ty = self.lower_addr_of(inner, &ispan)?;
                    let from_ir = self.env.intern_ir(&addr_ty);
                    let to_ir = self.env.intern_ir(target);
                    if from_ir != to_ir {
                        self.emit(InstructionV2::CastAt {
                            from: from_ir,
                            to: to_ir,
                            mode: CastMode::PtrToPtr,
                            source: self.span(span),
                        });
                    }
                    return Ok(target.clone());
                }
                let src_ty = self.lower_expr(inner)?;
                if *target == C11Type::Void {
                    if src_ty != C11Type::Void {
                        self.emit(InstructionV2::Drop);
                    }
                    return Ok(C11Type::Void);
                }
                if src_ty == C11Type::Void {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-CONVERSION",
                        "type_check",
                        "cannot convert void expression to scalar type",
                    ));
                }
                self.emit_explicit_cast(&src_ty, target, span)?;
                Ok(target.clone())
            }
            Expr::Unary(op, inner, span) => self.lower_unary(*op, inner, span),
            Expr::Binary(BinOp::And, l, r, span) => self.lower_logical(l, r, false, span),
            Expr::Binary(BinOp::Or, l, r, span) => self.lower_logical(l, r, true, span),
            Expr::Binary(op, l, r, span) => self.lower_binary(*op, l, r, span),
            Expr::Ternary(cond, yes, no, span) => self.lower_ternary(cond, yes, no, span),
            Expr::Comma(l, r, _) => {
                let lty = self.lower_expr(l)?;
                if lty != C11Type::Void {
                    self.emit(InstructionV2::Drop);
                }
                self.lower_expr(r)
            }
            Expr::PostIncDec(target, is_inc, span) => {
                let old_ty = self.lower_expr(target)?;
                let old_slot = self.alloc_slot(&old_ty, span.clone())?;
                self.emit(InstructionV2::StoreLocal(old_slot));
                let op = if *is_inc { BinOp::Add } else { BinOp::Sub };
                let one = Expr::IntLit(C11Type::Int, 1, span.clone());
                let new_ty = self.lower_assignment(target, Some(op), &one, span)?;
                if new_ty != C11Type::Void {
                    self.emit(InstructionV2::Drop);
                }
                self.emit(InstructionV2::LoadLocal(old_slot));
                Ok(old_ty)
            }
            Expr::Assign(lhs, compound, rhs, span) => {
                self.lower_assignment(lhs, *compound, rhs, span)
            }
            Expr::Call(callee, args, span) => self.lower_call(callee, args, span),
        }
    }
}

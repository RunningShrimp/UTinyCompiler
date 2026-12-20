use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_member_expr(&mut self, expr: &Expr) -> C11Result<C11Type> {
        match expr {
            Expr::Arrow(base, fname, span) => {
                self.check_null_pointer_deref(base, span)?;
                // ISO C11 §6.7.2.1p18: flexible array member `ptr->flex` decays to `elem_ty *` at `(uint8_t*)ptr + flex_off`
                let flex_info = match self.infer_generic_ctrl_type(base) {
                    Ok(C11Type::Pointer { target, .. }) => {
                        self.env.flex_member_info(target.strip_aligned(), fname)
                    }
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
                let bf_base = match self.infer_generic_ctrl_type(base) {
                    Ok(C11Type::Pointer { target, .. }) => match target.strip_aligned() {
                        C11Type::Struct(sid) => Some((false, *sid)),
                        C11Type::Union(uid) => Some((true, *uid)),
                        _ => None,
                    },
                    _ => None,
                };
                let is_bf = bf_base.is_some_and(|(is_u, id)| {
                    self.env
                        .resolve_member_path(is_u, id, fname)
                        .and_then(|p| p.last().cloned())
                        .is_some_and(|(u, aid, fi, _)| {
                            !u && self.env.structs[aid].fields[fi].bitfield.is_some()
                        })
                });
                if is_bf {
                    let (is_u, id) = bf_base.expect("bitfield base");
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
                    let target_ty = target.strip_aligned().clone();
                    let ptr_ir = self.env.intern_ir(&pty);
                    self.emit(InstructionV2::LoadPtrAt {
                        ptr_ty: ptr_ir,
                        volatile: quals.is_volatile,
                        atomic: quals.is_atomic,
                        source: self.span(span),
                    });
                    let path = self
                        .env
                        .resolve_member_path(is_u, id, fname)
                        .expect("bitfield path");
                    let mut cur_ty = target_ty;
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
                // C11 6.3.2.1p3: `e->arr` with an array member is an array
                // lvalue; whenever its value is needed (anything except
                // sizeof/_Alignof/unary `&`) it decays to a pointer to its
                // first element. This is the runtime source of truth for
                // every base shape; the `expr_static_ty` fast paths only
                // cover bases they can resolve syntactically (`(&obj)->cap`
                // from the boot_cpu_has macro chain, `(call())->cap`,
                // `(p + 0)->cap` reach this value path).
                if let C11Type::Array(elem, _) = target.strip_aligned() {
                    let fptr_ir = self.env.intern_ir(&fptr_ty);
                    let elem_ptr_ty = C11Type::Pointer {
                        target: elem.clone(),
                        quals,
                    };
                    let elem_ptr_ir = self.env.intern_ir(&elem_ptr_ty);
                    self.emit(InstructionV2::CastAt {
                        from: fptr_ir,
                        to: elem_ptr_ir,
                        mode: CastMode::PtrToPtr,
                        source: self.span(span),
                    });
                    return Ok(elem_ptr_ty);
                }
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
                let union_cell = matches!(
                    base.as_ref(),
                    Expr::Var(vname, _)
                        if self.find_local(vname).is_some_and(|l| {
                            l.is_stack_cell && matches!(l.ty, C11Type::Union(_))
                        })
                );
                let bf_leaf = matches!(
                    base.as_ref(),
                    Expr::Var(vname, _)
                        if self.find_local(vname).is_some_and(|l| match &l.ty {
                            C11Type::Union(uid) => self
                                .env
                                .resolve_member_path(true, *uid, fname)
                                .and_then(|p| p.last().cloned())
                                .is_some_and(|(u, aid, fi, _)| {
                                    !u && self.env.structs[aid].fields[fi].bitfield.is_some()
                                }),
                            _ => false,
                        })
                );
                if union_cell && !bf_leaf {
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
                let base_ty = self.lower_expr(base)?;
                if base_ty.is_poisoned() {
                    self.record_suppressed_once();
                    return Ok(C11Type::Error);
                }
                let base_ty = base_ty.strip_aligned().clone();
                match base_ty {
                    C11Type::Struct(sid) => {
                        let sname = self.env.structs[sid].name.clone();
                        if self.env.member_ambiguous(&base_ty, fname) {
                            return Err(c11_error(
                                self.file,
                                span.clone(),
                                "E-TYPE-UNKNOWN-FIELD",
                                "type_check",
                                format!(
                                    "struct {sname} has ambiguous field {fname}: redeclared through anonymous struct/union members"
                                ),
                            ));
                        }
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
                        if self.env.member_ambiguous(&base_ty, fname) {
                            return Err(c11_error(
                                self.file,
                                span.clone(),
                                "E-TYPE-UNKNOWN-FIELD",
                                "type_check",
                                format!(
                                    "union {uname} has ambiguous field {fname}: redeclared through anonymous struct/union members"
                                ),
                            ));
                        }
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
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

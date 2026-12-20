use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lvalue_root_uses_memory(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Deref(..) | Expr::Arrow(..) => true,
            Expr::Var(name, _) => self.find_local(name).is_some_and(|l| {
                l.is_stack_cell || matches!(l.ty, C11Type::Pointer { .. } | C11Type::Vla(_))
            }),
            Expr::Field(b, _, _) | Expr::Index(b, _, _) => self.lvalue_root_uses_memory(b),
            _ => false,
        }
    }

    pub(super) fn decompose_value_lvalue(
        &mut self,
        expr: &Expr,
    ) -> C11Result<(Local, Vec<LvalueStep>, C11Type)> {
        match expr {
            Expr::Var(name, span) => {
                let loc = self.lookup_local(name, span)?;
                if let Some(facts) = self.facts.as_deref_mut() {
                    facts.local(self.file, span, &loc.declaration);
                }
                let ty = loc.ty.clone();
                Ok((loc, Vec::new(), ty))
            }
            Expr::Field(base, fname, span) => {
                let (root, mut steps, base_ty) = self.decompose_value_lvalue(base)?;
                let (is_union, agg_id, agg_desc) = match base_ty {
                    C11Type::Struct(sid) => {
                        (false, sid, format!("struct {}", self.env.structs[sid].name))
                    }
                    C11Type::Union(uid) => {
                        (true, uid, format!("union {}", self.env.unions[uid].name))
                    }
                    _ => {
                        return Err(c11_error(
                            self.file,
                            span.clone(),
                            "E-TYPE-UNKNOWN-FIELD",
                            "type_check",
                            format!("cannot assign field {fname} on non-struct/union"),
                        ));
                    }
                };
                let Some(path) = self.env.resolve_member_path(is_union, agg_id, fname) else {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-UNKNOWN-FIELD",
                        "type_check",
                        format!("{agg_desc} has no field {fname}"),
                    ));
                };
                let mut cur_ty = base_ty;
                for (step_is_union, _step_agg_id, fidx, fty) in path {
                    if !step_is_union {
                        steps.push(LvalueStep::Field(cur_ty, fidx));
                    } else {
                        steps.push(LvalueStep::UnionField(cur_ty, fidx, span.clone()));
                    }
                    cur_ty = fty;
                }
                Ok((root, steps, cur_ty))
            }
            Expr::Index(base, idx_expr, span) => {
                let base_name = match base.as_ref() {
                    Expr::Var(name, _) => Some(name.clone()),
                    _ => None,
                };
                let (root, mut steps, base_ty) = self.decompose_value_lvalue(base)?;
                let C11Type::Array(elem_ty, len) = base_ty.clone() else {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-INDEX",
                        "type_check",
                        "cannot index non-array lvalue",
                    ));
                };
                let unsized_extern = root.is_static_or_global
                    && base_name
                        .as_deref()
                        .is_some_and(|n| self.env.global_unsized_externs.contains(n));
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
                            err.related.push(
                                RelatedSpan::new(
                                    self.file,
                                    root.declaration.start,
                                    root.declaration.end,
                                    format!("array of length {len} declared here"),
                                )
                                .with_kind("declaration"),
                            );
                            return Err(err);
                        }
                    }
                }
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
                let stored_idx_ty = if matches!(idx_ty, C11Type::Enum(_)) {
                    let under = self.env.unwrap_enum(&idx_ty).clone();
                    self.emit_unwrap_enum(&idx_ty, &under);
                    under
                } else {
                    idx_ty
                };
                let idx_slot = self.alloc_slot(&stored_idx_ty, idx_expr.span())?;
                self.emit(InstructionV2::StoreLocal(idx_slot));
                steps.push(LvalueStep::Index(base_ty, idx_slot, idx_expr.span()));
                Ok((root, steps, *elem_ty))
            }
            _ => Err(c11_error(
                self.file,
                expr.span(),
                "E-C11-LVALUE",
                "type_check",
                "left-hand side of assignment must be a modifiable lvalue",
            )),
        }
    }

    pub(super) fn lower_unary(
        &mut self,
        op: UnaryOp,
        inner: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let src_ty = self.lower_expr(inner)?;
        if src_ty.is_poisoned() {
            self.record_suppressed_once();
            return Ok(C11Type::Error);
        }
        match op {
            UnaryOp::Plus => {
                if !src_ty.is_arithmetic() {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "unary '+' requires arithmetic operand",
                    ));
                }
                let promoted = if src_ty.is_integer() {
                    src_ty.integer_promotion(self.env)
                } else {
                    src_ty.clone()
                };
                self.emit_implicit_convert(&src_ty, &promoted, span)?;
                Ok(promoted)
            }
            UnaryOp::Neg => {
                if !src_ty.is_arithmetic() {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "unary '-' requires arithmetic operand",
                    ));
                }
                let promoted = if src_ty.is_integer() {
                    src_ty.integer_promotion(self.env)
                } else {
                    src_ty.clone()
                };
                self.emit_implicit_convert(&src_ty, &promoted, span)?;
                self.emit_unary_arith(&promoted, IntOp::Neg, FloatOp::Neg, ComplexOp::Neg, span);
                Ok(promoted)
            }
            UnaryOp::BitNot => {
                if !src_ty.is_integer() {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "unary '~' requires integer operand",
                    ));
                }
                let promoted = src_ty.integer_promotion(self.env);
                self.emit_implicit_convert(&src_ty, &promoted, span)?;
                let ir_ty = self.env.intern_ir(&promoted);
                let ovf = self.int_overflow(&promoted);
                self.emit(InstructionV2::IntOpAt {
                    ty: ir_ty,
                    op: IntOp::BitNot,
                    overflow: ovf,
                    source: self.span(span),
                });
                Ok(promoted)
            }
            UnaryOp::Not => {
                // C11 6.5.3.3p1 wants a scalar operand: an array decays to
                // a pointer first (W9M-1).
                let src_ty = self.decay_array_operand(src_ty, span)?;
                self.emit_scalar_to_bool(&src_ty, span)?;
                self.emit(InstructionV2::Not);
                let bool_id = self.env.table.bool_id();
                let i32_id = self.env.table.i32_id();
                self.emit(InstructionV2::CastAt {
                    from: bool_id,
                    to: i32_id,
                    mode: CastMode::BoolToInt,
                    source: self.span(span),
                });
                Ok(C11Type::Int)
            }
            UnaryOp::Real | UnaryOp::Imag => {
                if let Some(real_ty) = src_ty.complex_real_type() {
                    let cop = if matches!(op, UnaryOp::Real) {
                        ComplexOp::Real
                    } else {
                        ComplexOp::Imag
                    };
                    let ir_ty = self.env.intern_ir(&src_ty);
                    self.emit(InstructionV2::ComplexOpAt {
                        ty: ir_ty,
                        op: cop,
                        source: self.span(span),
                    });
                    Ok(real_ty)
                } else if src_ty.is_arithmetic() {
                    if matches!(op, UnaryOp::Imag) {
                        self.emit(InstructionV2::Drop);
                        let ir_ty = self.env.intern_ir(&src_ty);
                        self.emit(InstructionV2::ZeroInit(ir_ty));
                    }
                    Ok(src_ty)
                } else {
                    Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-TYPE-OPERATOR",
                        "type_check",
                        "__real__/__imag__ requires arithmetic operand",
                    ))
                }
            }
        }
    }
}

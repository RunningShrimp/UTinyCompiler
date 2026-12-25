use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Resolve a `_Generic` selection to the chosen association expression,
    /// cloned so callers can lower it without holding a borrow of `assocs`.
    pub(in crate::c11::body) fn select_generic_expr(
        &mut self,
        ctrl: &Expr,
        assocs: &[(Option<C11Type>, Expr)],
        span: &Range<usize>,
    ) -> C11Result<Expr> {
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
        Ok(chosen.clone())
    }

    pub(super) fn lower_type_op_expr(&mut self, expr: &Expr) -> C11Result<C11Type> {
        match expr {
            Expr::Generic { ctrl, assocs, span } => {
                let chosen = self.select_generic_expr(ctrl, assocs, span)?;
                self.lower_expr(&chosen)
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
            Expr::AlignofValue(inner, span) => {
                let al = self.eval_alignof_expr(inner, span)?;
                let u64_id = self.env.table.u64_id();
                self.emit(InstructionV2::ConstInt {
                    ty: u64_id,
                    bits: al,
                });
                Ok(C11Type::ULong)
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
                // GNU cast-to-union: `(union U) value` constructs the union with the
                // member compatible with the operand's type (ibs.c 476).
                if let C11Type::Union(uid) = target.strip_aligned() {
                    let src_ty = if self.expr_is_array_lvalue(inner) {
                        self.lower_expr_decayed(inner)?
                    } else {
                        self.lower_expr(inner)?
                    };
                    let fields = self.env.unions[*uid].fields.clone();
                    let chosen = fields
                        .iter()
                        .enumerate()
                        .find(|(_, (_, fty))| c11_types_compatible(&src_ty, fty, self.env));
                    let Some((fi, (_, fty))) = chosen else {
                        let exp_s = self.env.display_name(target);
                        let act_s = self.env.display_name(&src_ty);
                        return Err(c11_error(
                            self.file,
                            span.clone(),
                            "E-TYPE-ASSIGN",
                            "type_check",
                            format!("incompatible types: cannot convert {act_s} to {exp_s}"),
                        ));
                    };
                    let fty = fty.clone();
                    self.emit_implicit_convert(&src_ty, &fty, span)?;
                    let ty = self.env.unions[*uid].ir_id;
                    self.emit(InstructionV2::MakeUnion { ty, field_idx: fi });
                    return Ok(target.clone());
                }
                // r14 card 4: a 128-bit rvalue tree cast to a narrower type
                // is evaluated as 64-bit (lo, hi) pairs; the loaded low half
                // is the carrier value the cast below then converts.
                if let Some(src_static) = self.expr_static_ty(inner) {
                    if Self::is_i128_type(&src_static)
                        && !Self::is_i128_type(target)
                        && self.i128_pair_supported(inner)
                    {
                        let (lo, _hi) = self.lower_i128_pair(inner)?;
                        self.emit(InstructionV2::LoadLocal(lo));
                        if matches!(src_static.strip_aligned(), C11Type::Int128) {
                            self.u64_to_i64(span);
                        }
                        if *target == C11Type::Void {
                            self.emit(InstructionV2::Drop);
                            return Ok(C11Type::Void);
                        }
                        self.emit_explicit_cast(&src_static, target, span)?;
                        return Ok(target.clone());
                    }
                }
                // C11 6.5.4p5 + 6.3.2.1p3: an array operand decays to a pointer
                // to its first element before the conversion, so
                // `(unsigned long)_sdata` is pointer→integer (W9M-2, kernel
                // sections.h). `lower_expr` alone would load the aggregate.
                let src_ty = if self.expr_is_array_lvalue(inner) {
                    self.lower_expr_decayed(inner)?
                } else {
                    self.lower_expr(inner)?
                };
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
                if self.emit_func_ptr_explicit_cast(&src_ty, target, span)? {
                    return Ok(target.clone());
                }
                self.emit_explicit_cast(&src_ty, target, span)?;
                Ok(target.clone())
            }
            _ => unreachable!("this expression family is dispatched elsewhere"),
        }
    }
}

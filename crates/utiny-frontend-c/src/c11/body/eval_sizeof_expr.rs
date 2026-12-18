use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn eval_sizeof_expr(&self, expr: &Expr, span: &Range<usize>) -> C11Result<u64> {
        let ty = match expr {
            Expr::StringLit(bytes, _) => return Ok((bytes.len() + 1) as u64),
            Expr::IntLit(t, _, _) | Expr::FloatLit(t, _, _, _) | Expr::Cast(t, _, _) => t.clone(),
            Expr::Null(_) => C11Type::Pointer {
                target: Box::new(C11Type::Void),
                quals: Qualifiers::default(),
            },
            Expr::Var(name, _) => {
                if let Some(l) = self.find_local(name) {
                    // W5-H2 (decision 27): a surfaced `extern T arr[];` with
                    // no completed definition carries the length-1
                    // placeholder (C11 6.9.2): reject like clang.
                    if matches!(l.ty, C11Type::Array(_, 1))
                        && self.env.global_unsized_externs.contains(name)
                    {
                        return Err(c11_error(
                            self.file,
                            span.clone(),
                            "E-TYPE-INCOMPLETE",
                            "type_check",
                            "cannot apply sizeof to incomplete type",
                        ));
                    }
                    l.ty
                } else if let Some((et, _)) = self.env.enum_consts.get(name) {
                    et.clone()
                } else {
                    C11Type::Int
                }
            }
            Expr::Deref(inner, _) => match self.expr_static_ty(inner) {
                Some(C11Type::Pointer { target, .. }) | Some(C11Type::Array(target, _)) => *target,
                _ => C11Type::Int,
            },
            Expr::Index(base, _, _) => match self.expr_static_ty(base) {
                Some(C11Type::Array(elem, _)) | Some(C11Type::Pointer { target: elem, .. }) => {
                    *elem
                }
                _ => C11Type::Int,
            },
            Expr::AddrOf(..) => C11Type::Pointer {
                target: Box::new(C11Type::Void),
                quals: Qualifiers::default(),
            },
            Expr::Field(..) | Expr::Arrow(..) => match self.expr_static_ty(expr) {
                Some(t) => t,
                _ => C11Type::Int,
            },
            Expr::CondOmitted(a, b, _) => {
                // sizeof never evaluates: unify the two static operand
                // types exactly like the equivalent `c ? a : b`.
                match (self.expr_static_ty(a), self.expr_static_ty(b)) {
                    (Some(x), Some(y)) if x.is_arithmetic() && y.is_arithmetic() => {
                        C11Type::usual_arith_conv(&x, &y, self.env)
                    }
                    (Some(x), _) => x,
                    (None, Some(y)) => y,
                    (None, None) => C11Type::Int,
                }
            }
            _ => C11Type::Int,
        };
        let Some((sz, _)) = self.env.size_and_align(&ty) else {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-INCOMPLETE",
                "type_check",
                "cannot apply sizeof to incomplete type",
            ));
        };
        Ok(sz)
    }

    pub(super) fn expr_is_array_lvalue(&self, expr: &Expr) -> bool {
        matches!(self.expr_static_ty(expr), Some(C11Type::Array(..)))
    }

    pub(super) fn lower_expr_converted(
        &mut self,
        expr: &Expr,
        expected: &C11Type,
    ) -> C11Result<()> {
        // GNU transparent_union (W4-A): a statically typed member argument is
        // passed by value through MakeUnion ahead of the plain machinery.
        if matches!(expected.strip_aligned(), C11Type::Union(id) if self.env.unions[*id].transparent)
            && self.lower_transparent_union_arg(expr, expected)?
        {
            return Ok(());
        }
        if matches!(expected, C11Type::Pointer { .. } | C11Type::FuncPtr { .. })
            && expr.const_int_value(self.env) == Some(0)
        {
            let tir = self.env.intern_ir(expected);
            self.emit(InstructionV2::ConstNull(tir));
            return Ok(());
        }
        if matches!(expected, C11Type::Pointer { .. }) {
            if let Expr::Var(name, vspan) = expr {
                if let Some(loc) = self.find_local(name) {
                    if let C11Type::Array(ref elem, _) = loc.ty {
                        if loc.is_stack_cell {
                            if let Some(facts) = self.facts.as_deref_mut() {
                                facts.local(self.file, vspan, &loc.declaration);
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
                            return self.emit_implicit_convert(&elem_ptr_ty, expected, vspan);
                        }
                    }
                }
            } else if matches!(
                expr,
                Expr::Field(..) | Expr::Arrow(..) | Expr::Index(..) | Expr::Deref(..)
            ) && self.expr_is_array_lvalue(expr)
            {
                let espan = expr.span();
                let addr_ty = self.lower_addr_of(expr, &espan)?;
                if let C11Type::Pointer {
                    ref target,
                    quals: pq,
                } = addr_ty
                {
                    if let C11Type::Array(ref elem, _) = **target {
                        let arr_ptr_ir = self.env.intern_ir(&addr_ty);
                        let elem_ptr_ty = C11Type::Pointer {
                            target: elem.clone(),
                            quals: pq,
                        };
                        let elem_ptr_ir = self.env.intern_ir(&elem_ptr_ty);
                        self.emit(InstructionV2::CastAt {
                            from: arr_ptr_ir,
                            to: elem_ptr_ir,
                            mode: CastMode::PtrToPtr,
                            source: self.span(&espan),
                        });
                        return self.emit_implicit_convert(&elem_ptr_ty, expected, &espan);
                    }
                }
            }
        }
        let aty = self.lower_expr(expr)?;
        // GNU transparent_union (W4-A): match on the lowered type for
        // statically opaque expressions (address-of, casts, ...).
        if matches!(expected.strip_aligned(), C11Type::Union(id) if self.env.unions[*id].transparent)
            && !aty.is_poisoned()
            && self.lower_transparent_union_wrap(expr, expected, &aty)?
        {
            return Ok(());
        }
        self.check_implicit_narrowing(expr, &aty, expected, None);
        self.emit_implicit_convert(&aty, expected, &expr.span())
    }

    pub(super) fn lower_call_args(
        &mut self,
        args: &[Expr],
        param_tys: &[C11Type],
    ) -> C11Result<()> {
        let need_spill = self.current.is_some() && args.iter().skip(1).any(Expr::can_branch);
        if need_spill {
            let mut slots = Vec::with_capacity(args.len());
            for (arg_idx, (arg, param_ty)) in args.iter().zip(param_tys).enumerate() {
                if let Err(mut err) = self.lower_expr_converted(arg, param_ty) {
                    if err.anchor.is_none() {
                        err.anchor = Some(format!("fn:{}/arg:{arg_idx}", self.function));
                    }
                    if self.in_recovery_mode() {
                        self.push_diag(err);
                        continue;
                    }
                    return Err(err);
                }
                let slot = self.alloc_slot(param_ty, arg.span())?;
                self.emit(InstructionV2::StoreLocal(slot));
                slots.push(slot);
            }
            for slot in slots {
                self.emit(InstructionV2::LoadLocal(slot));
            }
        } else {
            for (arg_idx, (arg, param_ty)) in args.iter().zip(param_tys).enumerate() {
                if let Err(mut err) = self.lower_expr_converted(arg, param_ty) {
                    if err.anchor.is_none() {
                        err.anchor = Some(format!("fn:{}/arg:{arg_idx}", self.function));
                    }
                    if self.in_recovery_mode() {
                        self.push_diag(err);
                        continue;
                    }
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    pub(super) fn lower_condition(&mut self, expr: &Expr) -> C11Result<()> {
        let ty = self.lower_expr(expr)?;
        self.emit_scalar_to_bool(&ty, &expr.span())
    }

    pub(super) fn emit_scalar_to_bool(
        &mut self,
        from: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<()> {
        if from.is_poisoned() {
            self.record_suppressed_once();
            return Ok(());
        }
        if !from.is_scalar() {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "non-scalar expression cannot be used as condition",
            ));
        }
        if *from == C11Type::Bool {
            return Ok(());
        }
        let actual_from = if matches!(from, C11Type::Enum(_)) {
            let under = self.env.unwrap_enum(from).clone();
            self.emit_unwrap_enum(from, &under);
            under
        } else {
            from.clone()
        };
        let from_ir = self.env.intern_ir(&actual_from);
        let bool_id = self.env.table.bool_id();
        self.emit(InstructionV2::CastAt {
            from: from_ir,
            to: bool_id,
            mode: CastMode::ScalarToBool,
            source: self.span(span),
        });
        Ok(())
    }

    pub(super) fn emit_unwrap_enum(&mut self, enum_ty: &C11Type, under: &C11Type) {
        let from_ir = self.env.intern_ir(enum_ty);
        let to_ir = self.env.intern_ir(under);
        self.emit(InstructionV2::UnwrapNamed {
            from: from_ir,
            to: to_ir,
        });
    }

    pub(super) fn emit_explicit_cast(
        &mut self,
        from: &C11Type,
        to: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<()> {
        if matches!(from, C11Type::Pointer { .. }) && matches!(to, C11Type::Pointer { .. }) {
            let fir = self.env.intern_ir(from);
            let tir = self.env.intern_ir(to);
            if fir != tir {
                self.emit(InstructionV2::CastAt {
                    from: fir,
                    to: tir,
                    mode: CastMode::PtrToPtr,
                    source: self.span(span),
                });
            }
            return Ok(());
        }
        if matches!(from, C11Type::Pointer { .. }) && to.is_integer() {
            self.emit_ptr_int_cast(from, to, CastMode::PtrToInt, span);
            return Ok(());
        }
        if from.is_integer() && matches!(to, C11Type::Pointer { .. }) {
            self.emit_ptr_int_cast(from, to, CastMode::IntToPtr, span);
            return Ok(());
        }
        self.emit_implicit_convert(from, to, span)
    }
}

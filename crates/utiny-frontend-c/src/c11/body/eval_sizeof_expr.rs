use super::*;

mod decay_array_operand_fn;
mod sizeof_operand_error_fn;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// `sizeof(expr)`: the size of the operand's static type (C11 6.5.3.4p2:
    /// the operand is not evaluated). W9-H3: every shape is typed by
    /// `expr_static_ty`; a shape or name whose type is not known is an error,
    /// never a guessed `int` (which silently made `sizeof(1.0 + 1)` 4).
    pub(super) fn eval_sizeof_expr(&mut self, expr: &Expr, span: &Range<usize>) -> C11Result<u64> {
        let ty = self.sizeof_operand_ty(expr, span)?;
        // GNU extension (clang 21.1.8 `-std=gnu11`: `sizeof(*(void *)p)` is 1;
        // `-std=c11 -pedantic` warns `-Wpointer-arith`): a `void`-typed operand
        // has size 1. The kernel's `__is_constexpr` (include/linux/const.h)
        // tells a null pointer constant from `void *` by exactly this size
        // (C11 6.5.15p6), so the strict profile keeps the error below.
        if matches!(ty.strip_aligned(), C11Type::Void) && self.is_gnu_dialect() {
            return Ok(1);
        }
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

    /// Type of a `sizeof(expr)` operand. W5-H2 (decision 27): a surfaced
    /// `extern T arr[];` with no completed definition carries the length-1
    /// placeholder (C11 6.9.2): reject like clang. Only the visible
    /// file-scope binding is sizeless; a local array shadowing the name is a
    /// complete local type.
    pub(super) fn sizeof_operand_ty(
        &mut self,
        expr: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        if let Expr::Var(name, _) = expr {
            if self.find_local(name).is_some_and(|l| l.is_static_or_global)
                && self.env.global_unsized_externs.contains(name)
                && matches!(self.expr_static_ty(expr), Some(C11Type::Array(_, 1)))
            {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-TYPE-INCOMPLETE",
                    "type_check",
                    "cannot apply sizeof to incomplete type",
                ));
            }
        }
        self.expr_static_ty(expr)
            .ok_or_else(|| self.sizeof_operand_error(expr, span))
    }

    /// A memory-backed array lvalue: a name, member, element or deref whose
    /// static type is an array, i.e. a shape `lower_addr_of` can address.
    /// String and compound literals type as arrays too (W9-H3), but their
    /// decay is the plain lowering's job.
    pub(super) fn expr_is_array_lvalue(&mut self, expr: &Expr) -> bool {
        matches!(
            expr,
            Expr::Var(..) | Expr::Field(..) | Expr::Arrow(..) | Expr::Index(..) | Expr::Deref(..)
        ) && matches!(
            self.expr_static_ty(expr),
            Some(ref ty) if matches!(ty.strip_aligned(), C11Type::Array(..))
        )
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
                    if let C11Type::Array(elem, _) = loc.ty.strip_aligned() {
                        if loc.is_stack_cell {
                            if let Some(facts) = self.facts.as_deref_mut() {
                                facts.local(self.file, vspan, &loc.declaration);
                            }
                            self.emit(InstructionV2::LoadLocal(loc.slot));
                            let array_ty = loc.ty.strip_aligned().clone();
                            let arr_ptr_ir = self.env.ptr_ir_for(&array_ty, Qualifiers::default());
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
                    if let C11Type::Array(elem, _) = target.strip_aligned() {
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
        // C11 6.3.2.1p3: an array operand decays to a pointer before the
        // scalar test (W9M-1).
        let ty = self.decay_array_operand(ty, &expr.span())?;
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
        // A `_Bool` target is the `!= 0` conversion of any pointer (C11
        // 6.3.1.2p1), which `emit_implicit_convert` emits below; a `PtrToInt`
        // cast into the bool carrier is not a valid IR combination (W9M-2:
        // `(_Bool)arr`).
        if matches!(from, C11Type::Pointer { .. }) && to.is_integer() && *to != C11Type::Bool {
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

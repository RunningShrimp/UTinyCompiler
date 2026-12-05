use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_logical(
        &mut self,
        left: &Expr,
        right: &Expr,
        short_val: bool,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        self.lower_condition(left)?;
        if self.current.is_none() {
            let rty = self.lower_expr(right)?;
            self.emit_scalar_to_bool(&rty, &right.span())?;
            return Ok(C11Type::Int);
        }
        let slot = self.alloc_slot(&C11Type::Int, span.clone())?;
        let (yes, no) = self.branch();
        let (skip, eval) = if short_val { (yes, no) } else { (no, yes) };
        let join = self.new_block();
        let i32_id = self.env.table.i32_id();
        let bool_id = self.env.table.bool_id();
        self.current = skip;
        self.emit(InstructionV2::ConstInt {
            ty: i32_id,
            bits: u64::from(short_val),
        });
        self.emit(InstructionV2::StoreLocal(slot));
        self.jump(Some(join));

        self.current = eval;
        self.lower_condition(right)?;
        self.emit(InstructionV2::CastAt {
            from: bool_id,
            to: i32_id,
            mode: CastMode::BoolToInt,
            source: self.span(&right.span()),
        });
        self.emit(InstructionV2::StoreLocal(slot));
        self.jump(Some(join));

        self.current = Some(join);
        self.emit(InstructionV2::LoadLocal(slot));
        Ok(C11Type::Int)
    }

    pub(super) fn lower_ternary(
        &mut self,
        cond: &Expr,
        yes_expr: &Expr,
        no_expr: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        self.lower_condition(cond)?;
        let (yes_blk, no_blk) = self.branch();
        let join = self.current_or_new(yes_blk.or(no_blk));
        self.current = yes_blk;
        let y_ty = self.lower_expr(yes_expr)?;
        let y_slot = if y_ty != C11Type::Void && self.current.is_some() {
            let s = self.alloc_slot(&y_ty, yes_expr.span())?;
            self.emit(InstructionV2::StoreLocal(s));
            Some(s)
        } else {
            None
        };
        let y_end = self.current;

        self.current = no_blk;
        let n_ty = self.lower_expr(no_expr)?;
        let n_slot = if n_ty != C11Type::Void && self.current.is_some() {
            let s = self.alloc_slot(&n_ty, no_expr.span())?;
            self.emit(InstructionV2::StoreLocal(s));
            Some(s)
        } else {
            None
        };
        let n_end = self.current;

        let res_ty = if y_ty == C11Type::Void && n_ty == C11Type::Void {
            C11Type::Void
        } else if y_ty.is_arithmetic() && n_ty.is_arithmetic() {
            C11Type::usual_arith_conv(&y_ty, &n_ty, self.env)
        } else if c11_types_compatible(&y_ty, &n_ty, self.env)
            || (matches!(&y_ty, C11Type::Pointer { .. })
                && matches!(&n_ty, C11Type::Pointer { target, .. } if **target == C11Type::Void))
        {
            y_ty.clone()
        } else if matches!(&n_ty, C11Type::Pointer { .. })
            && matches!(&y_ty, C11Type::Pointer { target, .. } if **target == C11Type::Void)
        {
            n_ty.clone()
        } else if let (
            C11Type::Pointer {
                target: t1,
                quals: q1,
            },
            C11Type::Pointer {
                target: t2,
                quals: q2,
            },
        ) = (&y_ty, &n_ty)
        {
            if c11_types_compatible(t1, t2, self.env) {
                C11Type::Pointer {
                    target: t1.clone(),
                    quals: Qualifiers {
                        is_const: q1.is_const || q2.is_const,
                        is_volatile: q1.is_volatile || q2.is_volatile,
                        is_restrict: q1.is_restrict || q2.is_restrict,
                        is_atomic: q1.is_atomic || q2.is_atomic,
                    },
                }
            } else {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-TYPE-OPERATOR",
                    "type_check",
                    "incompatible branches in ternary expression",
                ));
            }
        } else {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "incompatible branches in ternary expression",
            ));
        };

        if res_ty == C11Type::Void {
            if let Some(yb) = y_end {
                self.current = Some(yb);
                self.jump(join);
            }
            if let Some(nb) = n_end {
                self.current = Some(nb);
                self.jump(join);
            }
            self.current = join;
            return Ok(C11Type::Void);
        }

        let res_slot = self.alloc_slot_at_entry(&res_ty, span.clone())?;
        if let (Some(yb), Some(ys)) = (y_end, y_slot) {
            self.current = Some(yb);
            self.emit(InstructionV2::LoadLocal(ys));
            self.emit_implicit_convert(&y_ty, &res_ty, &yes_expr.span())?;
            self.emit(InstructionV2::StoreLocal(res_slot));
            self.jump(join);
        }
        if let (Some(nb), Some(ns)) = (n_end, n_slot) {
            self.current = Some(nb);
            self.emit(InstructionV2::LoadLocal(ns));
            self.emit_implicit_convert(&n_ty, &res_ty, &no_expr.span())?;
            self.emit(InstructionV2::StoreLocal(res_slot));
            self.jump(join);
        }
        self.current = join;
        self.emit(InstructionV2::LoadLocal(res_slot));
        Ok(res_ty)
    }

    pub(super) fn lower_variadic_stdio_call(
        &mut self,
        name: &str,
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let target_name = if name == "sscanf" && args.len() == 3 {
            "utiny_sscanf_d"
        } else if name == "printf" {
            match args.len() {
                1 => "utiny_printf_0",
                2 => {
                    let is_str_fmt = matches!(
                        &args[0],
                        Expr::StringLit(bytes, _) if bytes.windows(2).any(|w| w == b"%s")
                    );
                    if is_str_fmt {
                        "utiny_printf_s"
                    } else {
                        "utiny_printf_i"
                    }
                }
                _ => {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-C11-CALL-TYPE",
                        "type_check",
                        "unsupported variadic printf argument count",
                    ));
                }
            }
        } else if name == "sprintf" {
            match args.len() {
                2 => "utiny_sprintf_0",
                3 => {
                    // Inspect format string literal to choose double vs integer helper
                    let is_float_fmt = matches!(
                        &args[1],
                        Expr::StringLit(bytes, _) if bytes.iter().any(|b| matches!(b, b'f' | b'g' | b'e' | b'G' | b'F' | b'E'))
                    );
                    if is_float_fmt {
                        "utiny_sprintf_d"
                    } else {
                        "utiny_sprintf_i"
                    }
                }
                5 => "utiny_sprintf_iii",
                _ => {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-C11-CALL-TYPE",
                        "type_check",
                        "unsupported variadic sprintf argument count",
                    ));
                }
            }
        } else {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-C11-CALL-TYPE",
                "type_check",
                format!("unsupported variadic call to {name}"),
            ));
        };
        let target_sig = self
            .visible
            .get(target_name)
            .ok_or_else(|| {
                c11_error(
                    self.file,
                    span.clone(),
                    "E-C11-DECLARATION",
                    "type_check",
                    format!("virtual stdlib helper {target_name} is not declared"),
                )
            })?
            .clone();
        self.lower_call_args(args, &target_sig.params)?;
        if let Some(&fidx) = self.symbols.indices.get(target_name) {
            self.emit(InstructionV2::CallDirect { function: fidx });
        } else if let Some(&imp_idx) = self.symbols.extern_imports.and_then(|m| m.get(target_name))
        {
            self.emit(InstructionV2::CallExtern {
                import_idx: imp_idx,
            });
        }
        Ok(target_sig.return_type)
    }
}

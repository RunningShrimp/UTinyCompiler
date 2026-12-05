use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn emit_multi_expr(&mut self, expr: &Expr) -> Go1Result<()> {
        if !self.emit_ir || self.current_block.is_none() || expr.is_poisoned() {
            return Ok(());
        }
        match &expr.kind {
            ExprKind::Call { function, args } => self.emit_call(*function, args),
            ExprKind::MapIndex { base, key, map_ty } => {
                let bty = base.concrete_ty();
                let GoType::Map(kty, _) = self.env.underlying(map_ty).clone() else {
                    unreachable!()
                };
                self.emit_expr(base, &bty)?;
                self.emit_unwrap_to_underlying(&bty);
                self.emit_expr(key, &kty)?;
                let mir = self.env.intern_ir(map_ty);
                self.emit(InstructionV2::MapGetAt {
                    map_ty: mir,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::TypeAssert {
                base,
                src_iface_ty,
                target_ty,
                checked,
            } => {
                self.emit_expr(base, src_iface_ty)?;
                let src_ir = self.env.intern_ir(src_iface_ty);
                let tgt_ir = self.env.intern_ir(target_ty);
                self.emit(InstructionV2::TypeAssertAt {
                    src_iface_ty: src_ir,
                    target_ty: tgt_ir,
                    checked: *checked,
                    source: self.span(&expr.span),
                });
                Ok(())
            }
            ExprKind::CallIndirect { .. }
            | ExprKind::CallMethod { .. }
            | ExprKind::CallInterface { .. }
            | ExprKind::CallDirectTyped { .. }
            | ExprKind::StdlibIntrinsic { .. }
            | ExprKind::ChanRecv { .. } => {
                let dummy = GoType::Unit;
                self.emit_expr(expr, &dummy)
            }
            _ => {
                let ty = expr.concrete_ty();
                self.emit_expr(expr, &ty)
            }
        }
    }

    pub(super) fn emit_call(&mut self, func_idx: usize, args: &[Expr]) -> Go1Result<()> {
        let callee_name = self
            .indices
            .iter()
            .find_map(|(name, &i)| (i == func_idx).then_some(name.as_str()))
            .expect("callee exists");
        let param_tys: Vec<GoType> = self.definitions[callee_name]
            .params
            .iter()
            .map(|p| p.ty.clone())
            .collect();
        if args.iter().skip(1).any(Expr::can_branch) {
            let mut slots = Vec::with_capacity(args.len());
            for (arg, pty) in args.iter().zip(&param_tys) {
                self.emit_expr(arg, pty)?;
                let slot = self.new_local(pty, arg.span.clone())?;
                self.emit(InstructionV2::StoreLocal(slot));
                slots.push(slot);
            }
            for slot in slots {
                self.emit(InstructionV2::LoadLocal(slot));
            }
        } else {
            for (arg, pty) in args.iter().zip(&param_tys) {
                self.emit_expr(arg, pty)?;
            }
        }
        self.emit(InstructionV2::CallDirect { function: func_idx });
        Ok(())
    }

    pub(super) fn emit_logical(
        &mut self,
        left: &Expr,
        right: &Expr,
        short_val: bool,
    ) -> Go1Result<()> {
        let out = self.new_local(&GoType::Bool, left.span.start..right.span.end)?;
        self.emit_expr(left, &GoType::Bool)?;
        let short = self.new_block();
        let eval = self.new_block();
        let join = self.new_block();
        let (if_true, if_false) = if short_val {
            (short, eval)
        } else {
            (eval, short)
        };
        self.end_block(TerminatorV2::Branch { if_true, if_false });

        self.current_block = Some(short);
        self.emit(InstructionV2::ConstBool(short_val));
        self.emit(InstructionV2::StoreLocal(out));
        self.end_block(TerminatorV2::Jump { target: join });

        self.current_block = Some(eval);
        self.emit_expr(right, &GoType::Bool)?;
        self.emit(InstructionV2::StoreLocal(out));
        self.end_block(TerminatorV2::Jump { target: join });

        self.current_block = Some(join);
        self.emit(InstructionV2::LoadLocal(out));
        Ok(())
    }

    pub(super) fn emit_const(
        &mut self,
        val: &ConstValue,
        ty: &GoType,
        span: &Range<usize>,
    ) -> Go1Result<()> {
        let ir_ty = self.env.intern_ir(ty);
        match ty {
            GoType::Bool => {
                let ConstValue::Bool(b) = val else {
                    unreachable!("validated bool const")
                };
                self.emit(InstructionV2::ConstBool(*b));
            }
            t if t.is_integer() => {
                let (width, signed) = t.int_info().unwrap();
                let big = val
                    .as_exact_bigint()
                    .ok_or_else(|| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                let bits = big
                    .to_bits_checked(width.bits(), signed)
                    .ok_or_else(|| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                self.emit(InstructionV2::ConstInt { ty: ir_ty, bits });
            }
            GoType::Float32 => {
                let f = val
                    .as_exact_float()
                    .ok_or_else(|| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                let bits = f
                    .to_f32_bits()
                    .map_err(|_| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                self.emit(InstructionV2::ConstFloat {
                    ty: ir_ty,
                    bits: u64::from(bits),
                });
            }
            GoType::Float64 => {
                let f = val
                    .as_exact_float()
                    .ok_or_else(|| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                let bits = f
                    .to_f64_bits()
                    .map_err(|_| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                self.emit(InstructionV2::ConstFloat { ty: ir_ty, bits });
            }
            GoType::Complex64 => {
                let (re, im) = val
                    .as_exact_complex()
                    .ok_or_else(|| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                let rb = re
                    .to_f32_bits()
                    .map_err(|_| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                let ib = im
                    .to_f32_bits()
                    .map_err(|_| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                self.emit(InstructionV2::ConstComplex {
                    ty: ir_ty,
                    re_bits: u64::from(rb),
                    im_bits: u64::from(ib),
                });
            }
            GoType::Complex128 => {
                let (re, im) = val
                    .as_exact_complex()
                    .ok_or_else(|| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                let rb = re
                    .to_f64_bits()
                    .map_err(|_| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                let ib = im
                    .to_f64_bits()
                    .map_err(|_| const_overflow(self.cursor.file, span.clone(), ty, self.env))?;
                self.emit(InstructionV2::ConstComplex {
                    ty: ir_ty,
                    re_bits: rb,
                    im_bits: ib,
                });
            }
            GoType::String => {
                let ConstValue::Str(bytes) = val else {
                    unreachable!("validated string const")
                };
                self.emit(InstructionV2::ConstString(bytes.clone()));
            }
            GoType::Pointer(_)
            | GoType::Slice(_)
            | GoType::Map(_, _)
            | GoType::Func { .. }
            | GoType::Interface(_)
            | GoType::Chan(_, _) => {
                self.emit(InstructionV2::ConstNull(ir_ty));
            }
            GoType::Unit => {}
            _ => unreachable!(),
        }
        Ok(())
    }

    pub(super) fn declare_local(
        &mut self,
        name: &Token<'a>,
        ty: GoType,
        init: Option<&Expr>,
    ) -> Go1Result<()> {
        if let Some(prev) = self.scopes.last().and_then(|s| s.get(name.text)) {
            let mut err = go1_error(
                self.cursor.file,
                name.span.clone(),
                "E-GO1-BIND",
                "bind",
                format!("duplicate local {:?}", name.text),
            );
            err.related.push(RelatedSpan::new(
                self.cursor.file,
                prev.declaration.start,
                prev.declaration.end,
                "first declared here",
            ));
            return Err(err);
        }
        let init_is_nil = matches!(self.env.underlying(&ty), GoType::Pointer(_))
            && match init {
                None => true,
                Some(e) => matches!(e.kind, ExprKind::Const(ConstValue::Nil)),
            };
        let nil_span = if init_is_nil {
            Some(init.map_or_else(|| name.span.clone(), |e| e.span.clone()))
        } else {
            None
        };
        let escapes = self.escaped.contains(name.text);
        if escapes {
            let ptr_ty = GoType::Pointer(Box::new(ty.clone()));
            let ptr_ir = self.env.intern_ir(&ptr_ty);
            let slot = self.new_local(&ptr_ty, name.span.clone())?;
            self.emit(InstructionV2::HeapAllocAt {
                ptr_ty: ptr_ir,
                count_on_stack: false,
                source: self.span(&name.span),
            });
            self.emit(InstructionV2::StoreLocal(slot));
            if let Some(expr) = init {
                self.emit_expr(expr, &ty)?;
                let vslot = self.new_local(&ty, expr.span.clone())?;
                self.emit(InstructionV2::StoreLocal(vslot));
                self.emit(InstructionV2::LoadLocal(slot));
                self.emit(InstructionV2::LoadLocal(vslot));
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(&name.span),
                });
            }
            return self.register_local_full(name, slot, ty, true, init_is_nil, nil_span);
        }
        let slot = self.new_local(&ty, name.span.clone())?;
        if let Some(expr) = init {
            self.emit_expr(expr, &ty)?;
        } else {
            let ir_ty = self.env.intern_ir(&ty);
            self.emit(InstructionV2::ZeroInit(ir_ty));
        }
        self.emit(InstructionV2::StoreLocal(slot));
        self.register_local_full(name, slot, ty, false, init_is_nil, nil_span)
    }

    pub(super) fn register_local(
        &mut self,
        name: &Token<'a>,
        slot: usize,
        ty: GoType,
    ) -> Go1Result<()> {
        self.register_local_full(name, slot, ty, false, false, None)
    }
}

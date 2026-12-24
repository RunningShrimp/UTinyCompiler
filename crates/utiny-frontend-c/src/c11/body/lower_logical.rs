use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn lower_logical(
        &mut self,
        left: &Expr,
        right: &Expr,
        short_val: bool,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        if let Some(lv) = self.const_int_value_scoped(left) {
            let short_circuit = if short_val { lv != 0 } else { lv == 0 };
            let i32_id = self.env.table.i32_id();
            if short_circuit {
                self.probe_dead_condition(right)?;
                self.emit(InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: u64::from(short_val),
                });
                return Ok(C11Type::Int);
            }
            self.lower_condition(right)?;
            let bool_id = self.env.table.bool_id();
            self.emit(InstructionV2::CastAt {
                from: bool_id,
                to: i32_id,
                mode: CastMode::BoolToInt,
                source: self.span(&right.span()),
            });
            return Ok(C11Type::Int);
        }
        self.lower_condition(left)?;
        if self.current.is_none() {
            let rty = self.lower_expr(right)?;
            self.emit_scalar_to_bool(&rty, &right.span())?;
            return Ok(C11Type::Int);
        }
        let slot = self.alloc_slot(&C11Type::Int, span.clone())?;
        let (yes, no) = self.branch();
        let skip_facts = self.snapshot_value_facts();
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
        // `&&` evaluates the RHS when the left side is truthy; `||`
        // evaluates it when the left side is falsy.
        let mut pushed = Vec::new();
        self.collect_truthy_when(left, !short_val, &mut pushed);
        for name in &pushed {
            self.truthy_locals.push(name.clone());
        }
        self.conditional_expr_depth += 1;
        let right_res = self.lower_condition(right);
        self.conditional_expr_depth -= 1;
        for _ in &pushed {
            self.truthy_locals.pop();
        }
        right_res?;
        let eval_facts = self.snapshot_value_facts();
        self.emit(InstructionV2::CastAt {
            from: bool_id,
            to: i32_id,
            mode: CastMode::BoolToInt,
            source: self.span(&right.span()),
        });
        self.emit(InstructionV2::StoreLocal(slot));
        self.jump(Some(join));

        self.current = Some(join);
        self.merge_value_fact_snaps(&skip_facts, &eval_facts);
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
        if let Some(cv) = self.const_int_value_scoped(cond) {
            return self.lower_ternary_const(cv != 0, yes_expr, no_expr, span);
        }
        self.lower_condition(cond)?;
        let mut yes_truthy = Vec::new();
        self.collect_truthy_when(cond, true, &mut yes_truthy);
        let mut no_truthy = Vec::new();
        self.collect_truthy_when(cond, false, &mut no_truthy);
        self.conditional_expr_depth += 1;
        let res =
            self.lower_ternary_branches(yes_expr, no_expr, span, None, &yes_truthy, &no_truthy);
        self.conditional_expr_depth -= 1;
        res
    }

    /// GNU `a ?: b` (GCC "Omitted Operands"): `a` has been lowered exactly
    /// once into `a_slot` with type `a_ty`; the condition and the
    /// taken-as-is truth branch both read that slot. Type rules follow the
    /// equivalent `a ? a : b`.
    pub(super) fn lower_cond_omitted(
        &mut self,
        a: &Expr,
        b: &Expr,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        // Both operands integer constants: fold to `a != 0 ? a : b` right
        // on the lowering path — constant-then-lower channels (single
        // `case` labels, file-scope global initializers) still walk the
        // expression AST and emit code for it.
        if let (Some(av), Some(bv)) = (
            self.const_int_value_scoped(a),
            self.const_int_value_scoped(b),
        ) {
            let bits = if av != 0 { av } else { bv };
            let i32_id = self.env.table.i32_id();
            self.emit(InstructionV2::ConstInt {
                ty: i32_id,
                bits: bits as u64,
            });
            return Ok(C11Type::Int);
        }
        let a_ty = self.lower_expr_decayed(a)?;
        if a_ty == C11Type::Void {
            return Err(c11_error(
                self.file,
                a.span().clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "void operand in GNU omitted-middle conditional",
            ));
        }
        let a_slot = self.alloc_slot_at_entry(&a_ty, a.span().clone())?;
        self.emit(InstructionV2::StoreLocal(a_slot));
        self.emit(InstructionV2::LoadLocal(a_slot));
        self.emit_scalar_to_bool(&a_ty, &a.span())?;
        self.conditional_expr_depth += 1;
        let res = self.lower_ternary_branches(b, b, span, Some((a, a_slot, a_ty)), &[], &[]);
        self.conditional_expr_depth -= 1;
        res
    }

    /// Shared `?:` branch skeleton: lowers both arms, unifies the result
    /// type (arithmetic conversions / pointer rules as in C11 6.5.15) and
    /// threads the selected value through `res_slot` into the join block.
    /// `pre` carries the GNU omitted-middle condition slot: the truth arm
    /// then reads the already-evaluated `a` instead of re-lowering it.
    fn lower_ternary_branches(
        &mut self,
        yes_expr: &Expr,
        no_expr: &Expr,
        span: &Range<usize>,
        pre: Option<(&Expr, usize, C11Type)>,
        yes_truthy: &[String],
        no_truthy: &[String],
    ) -> C11Result<C11Type> {
        let pre_facts = self.snapshot_value_facts();
        let (yes_blk, no_blk) = self.branch();
        let join = self.current_or_new(yes_blk.or(no_blk));
        self.current = yes_blk;
        let yes_for_rules = pre.as_ref().map_or(yes_expr, |(a, _, _)| *a);
        let saved_yes_truthy = self.truthy_locals.len();
        self.truthy_locals.extend(yes_truthy.iter().cloned());
        let y_res = match &pre {
            Some((_, s, ty)) => {
                self.emit(InstructionV2::LoadLocal(*s));
                Ok(ty.clone())
            }
            None => self.lower_expr(yes_expr),
        };
        self.truthy_locals.truncate(saved_yes_truthy);
        let y_ty = y_res?;
        let y_slot = if y_ty != C11Type::Void && self.current.is_some() {
            let s = self.alloc_slot(&y_ty, yes_expr.span())?;
            self.emit(InstructionV2::StoreLocal(s));
            Some(s)
        } else {
            None
        };
        let y_end = self.current;
        let yes_facts = self.snapshot_value_facts();

        self.current = no_blk;
        self.restore_value_facts(&pre_facts);
        let saved_no_truthy = self.truthy_locals.len();
        self.truthy_locals.extend(no_truthy.iter().cloned());
        let n_res = self.lower_expr(no_expr);
        self.truthy_locals.truncate(saved_no_truthy);
        let n_ty = n_res?;
        let n_slot = if n_ty != C11Type::Void && self.current.is_some() {
            let s = self.alloc_slot(&n_ty, no_expr.span())?;
            self.emit(InstructionV2::StoreLocal(s));
            Some(s)
        } else {
            None
        };
        let n_end = self.current;
        let no_facts = self.snapshot_value_facts();
        if y_end.is_some() && n_end.is_some() {
            self.merge_value_fact_snaps(&yes_facts, &no_facts);
        } else if y_end.is_some() {
            self.restore_value_facts(&yes_facts);
        } else if n_end.is_some() {
            self.restore_value_facts(&no_facts);
        } else {
            self.restore_value_facts(&pre_facts);
        }

        let res_ty = self.ternary_common_type(&y_ty, &n_ty, yes_for_rules, no_expr, span)?;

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
            // C11 6.5.15: an integer constant expression 0 is a null
            // pointer constant and unifies with a pointer result type.
            // ConstNull generates the value on an empty operand stack, so
            // the branch load is skipped instead of stacked on top of it.
            if matches!(&res_ty, C11Type::Pointer { .. } | C11Type::FuncPtr { .. })
                && yes_for_rules.const_int_value(self.env) == Some(0)
            {
                let tir = self.env.intern_ir(&res_ty);
                self.emit(InstructionV2::ConstNull(tir));
            } else {
                self.emit(InstructionV2::LoadLocal(ys));
                self.emit_implicit_convert(&y_ty, &res_ty, &yes_for_rules.span())?;
            }
            self.emit(InstructionV2::StoreLocal(res_slot));
            self.jump(join);
        }
        if let (Some(nb), Some(ns)) = (n_end, n_slot) {
            self.current = Some(nb);
            // Same null-pointer-constant rule for the false arm: ConstNull
            // generates the value on an empty operand stack.
            if matches!(&res_ty, C11Type::Pointer { .. } | C11Type::FuncPtr { .. })
                && no_expr.const_int_value(self.env) == Some(0)
            {
                let tir = self.env.intern_ir(&res_ty);
                self.emit(InstructionV2::ConstNull(tir));
            } else {
                self.emit(InstructionV2::LoadLocal(ns));
                self.emit_implicit_convert(&n_ty, &res_ty, &no_expr.span())?;
            }
            self.emit(InstructionV2::StoreLocal(res_slot));
            self.jump(join);
        }
        self.current = join;
        self.emit(InstructionV2::LoadLocal(res_slot));
        Ok(res_ty)
    }
}

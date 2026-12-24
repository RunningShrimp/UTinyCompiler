use super::cond_expr_flow_fn::{ArmFacts, CondMerge};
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
        let base_snap = self.snapshot_cond_branch();
        let base_writes = self.snapshot_writes();
        // `&&` evaluates the RHS when the left side is truthy; `||`
        // evaluates it when the left side is falsy.
        let eval_left_truth = !short_val;
        let eval_truthy = self.truthy_ctx(Some(left), eval_left_truth, &[]);
        let skip_truthy = self.truthy_ctx(Some(left), short_val, &[]);
        let guard_eval = self.condition_tag(left, eval_left_truth);
        let guard_skip = self.condition_tag(left, short_val);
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
        let mut pushed = Vec::new();
        self.collect_truthy_when(left, eval_left_truth, &mut pushed);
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
        let eval_end = self.current;
        let eval_snap = self.snapshot_cond_branch();
        let eval_writes = self.changed_writes(&base_writes);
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
        self.merge_cond_branches(&CondMerge {
            then_snap: &eval_snap,
            else_snap: &base_snap,
            then_truthy: &eval_truthy,
            else_truthy: &skip_truthy,
            then_writes: &eval_writes,
            else_writes: &BTreeSet::new(),
            then_term: eval_end.is_none(),
            else_term: false,
            branch_span: span,
            cond_guards: (guard_eval.as_deref(), guard_skip.as_deref()),
        });
        self.restore_cond_nulls(&eval_snap);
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
        let guard_true = self.condition_tag(cond, true);
        let guard_false = self.condition_tag(cond, false);
        self.lower_condition(cond)?;
        let mut yes_truthy = Vec::new();
        self.collect_truthy_when(cond, true, &mut yes_truthy);
        let mut no_truthy = Vec::new();
        self.collect_truthy_when(cond, false, &mut no_truthy);
        self.conditional_expr_depth += 1;
        let res = self.lower_ternary_branches(
            yes_expr,
            no_expr,
            span,
            None,
            &ArmFacts {
                yes_truthy: &yes_truthy,
                no_truthy: &no_truthy,
                cond_guards: (guard_true.as_deref(), guard_false.as_deref()),
            },
        );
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
        let guard_true = self.condition_tag(a, true);
        let guard_false = self.condition_tag(a, false);
        let mut yes_truthy = Vec::new();
        self.collect_truthy_when(a, true, &mut yes_truthy);
        let mut no_truthy = Vec::new();
        self.collect_truthy_when(a, false, &mut no_truthy);
        self.conditional_expr_depth += 1;
        let res = self.lower_ternary_branches(
            b,
            b,
            span,
            Some((a, a_slot, a_ty)),
            &ArmFacts {
                yes_truthy: &yes_truthy,
                no_truthy: &no_truthy,
                cond_guards: (guard_true.as_deref(), guard_false.as_deref()),
            },
        );
        self.conditional_expr_depth -= 1;
        res
    }
}

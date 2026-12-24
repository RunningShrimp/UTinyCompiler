use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Commits a direct local-variable store after the RHS has been lowered:
    /// init/null/value/fact/guard bookkeeping plus flow-fact invalidation.
    pub(super) fn commit_var_assignment(
        &mut self,
        lhs: &Expr,
        rhs: &Expr,
        leaf_ty: &C11Type,
        compound: Option<BinOp>,
        span: &Range<usize>,
    ) {
        let Expr::Var(vname, _) = lhs else {
            return;
        };
        if self.in_dead_state() {
            return;
        }
        let was_zero_flag = matches!(self.flag_implies.get(vname), Some(FlagState::Zero));
        let rhs_is_null = matches!(leaf_ty, C11Type::Pointer { .. }) && self.is_null_ptr_const(rhs);
        let value_fact = if compound.is_none() {
            self.assigned_value_fact(vname, rhs, leaf_ty)
        } else {
            ValueFact::Unknown
        };
        let origins = self.assignment_origins(vname, compound, rhs_is_null);
        let conditional_init = self.conditional_expr_depth > 0;
        if let Some(lm) = self.find_local_mut(vname) {
            lm.init = InitState::Initialized;
            lm.init_guard.clear();
            lm.write_count += 1;
            lm.last_write_span = Some(span.clone());
            lm.definitely_null = rhs_is_null;
            lm.value_fact = value_fact;
            lm.null_assign_span = if rhs_is_null { Some(rhs.span()) } else { None };
            lm.origins = origins;
            lm.conditional_init = conditional_init;
        }
        self.clear_guard_refs(vname);
        self.invalidate_flow_facts(vname);
        if compound.is_none() {
            self.record_flag_implication(vname, rhs);
        } else if was_zero_flag
            && compound == Some(BinOp::Add)
            && self.const_int_value_scoped(rhs) == Some(1)
            && !self.addressed.contains(vname)
            && self.find_local(vname).is_some_and(|loc| {
                !loc.is_static_or_global && !loc.quals.is_volatile && !loc.quals.is_atomic
            })
        {
            // Incrementing a counter known zero makes it non-zero; record the
            // truthy flag state (mm/memblock.c `nr_new++` pairing).
            self.record_flag_implication(vname, rhs);
        } else {
            self.flag_implies.remove(vname);
        }
    }
}

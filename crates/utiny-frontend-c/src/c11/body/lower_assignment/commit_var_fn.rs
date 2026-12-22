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
        let rhs_is_null = matches!(leaf_ty, C11Type::Pointer { .. }) && self.is_null_ptr_const(rhs);
        let value_fact = if compound.is_none() {
            self.assigned_value_fact(vname, rhs, leaf_ty)
        } else {
            ValueFact::Unknown
        };
        if let Some(lm) = self.find_local_mut(vname) {
            lm.init = InitState::Initialized;
            lm.init_guard.clear();
            lm.write_count += 1;
            lm.last_write_span = Some(span.clone());
            lm.definitely_null = rhs_is_null;
            lm.value_fact = value_fact;
            lm.null_assign_span = if rhs_is_null { Some(rhs.span()) } else { None };
        }
        self.clear_guard_refs(vname);
        self.invalidate_flow_facts(vname);
        if compound.is_none() {
            self.record_flag_implication(vname, rhs);
        } else {
            self.flag_implies.remove(vname);
        }
    }
}

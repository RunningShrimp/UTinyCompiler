//! r18-U1: branch state snapshots/merges for conditional expressions
//! (`?:`, GNU `?:`, `&&`, `||`). Assignments inside an arm are conditional:
//! the join state must merge both reachable arms instead of keeping the
//! last-lowered arm's definite initialization.

use super::*;

type CondNullSnap = Vec<BTreeMap<String, (bool, Option<Range<usize>>)>>;

#[derive(Clone)]
pub(super) struct CondBranchSnap {
    pub(super) inits: InitSnap,
    pub(super) guards: Vec<BTreeMap<String, Vec<String>>>,
    pub(super) flags: BTreeMap<String, FlagState>,
    pub(super) nulls: CondNullSnap,
}

pub(super) struct ArmFacts<'a> {
    pub(super) yes_truthy: &'a [String],
    pub(super) no_truthy: &'a [String],
    pub(super) cond_guards: (Option<&'a str>, Option<&'a str>),
}

pub(super) struct CondMerge<'a> {
    pub(super) then_snap: &'a CondBranchSnap,
    pub(super) else_snap: &'a CondBranchSnap,
    pub(super) then_truthy: &'a [String],
    pub(super) else_truthy: &'a [String],
    pub(super) then_writes: &'a BTreeSet<String>,
    pub(super) else_writes: &'a BTreeSet<String>,
    pub(super) then_term: bool,
    pub(super) else_term: bool,
    pub(super) branch_span: &'a Range<usize>,
    pub(super) cond_guards: (Option<&'a str>, Option<&'a str>),
}

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn snapshot_cond_branch(&self) -> CondBranchSnap {
        let nulls = self
            .scopes
            .iter()
            .map(|sc| {
                sc.iter()
                    .map(|(name, loc)| {
                        (
                            name.clone(),
                            (loc.definitely_null, loc.null_assign_span.clone()),
                        )
                    })
                    .collect()
            })
            .collect();
        CondBranchSnap {
            inits: self.snapshot_inits(),
            guards: self.snapshot_guards(),
            flags: self.snapshot_flags(),
            nulls,
        }
    }

    /// Restores definite-assignment state before lowering the next arm.
    /// Null-deref facts deliberately keep the previous arm's last-write
    /// behaviour (see `restore_cond_nulls`), matching the pre-U1 flow.
    pub(super) fn restore_cond_branch(&mut self, snap: &CondBranchSnap) {
        for (sc, saved) in self.scopes.iter_mut().zip(snap.inits.iter()) {
            for (k, (init, _, _)) in saved {
                if let Some(loc) = sc.get_mut(k) {
                    loc.init = *init;
                }
            }
        }
        self.restore_guards(&snap.guards);
        self.restore_flags(&snap.flags);
    }

    /// Restores the null-flow facts of the arm that historically dominated
    /// the post-expression state (last lowered arm).
    pub(super) fn restore_cond_nulls(&mut self, snap: &CondBranchSnap) {
        for (sc, saved) in self.scopes.iter_mut().zip(snap.nulls.iter()) {
            for (name, (dnull, span)) in saved {
                if let Some(loc) = sc.get_mut(name) {
                    loc.definitely_null = *dnull;
                    loc.null_assign_span = span.clone();
                }
            }
        }
    }

    /// Truthy context of a condition branch: the ambient truthy list plus
    /// facts implied by `expr` at `when_true`, or just `extra` for arms whose
    /// condition facts were computed by the caller.
    pub(super) fn truthy_ctx(
        &self,
        expr: Option<&Expr>,
        when_true: bool,
        extra: &[String],
    ) -> Vec<String> {
        let mut ctx = self.truthy_locals.clone();
        if let Some(expr) = expr {
            self.collect_truthy_when(expr, when_true, &mut ctx);
        }
        for fact in extra {
            if !ctx.contains(fact) {
                ctx.push(fact.clone());
            }
        }
        ctx
    }

    pub(super) fn merge_cond_branches(&mut self, m: &CondMerge<'_>) {
        self.merge_branch_inits(&BranchMerge {
            then_snap: &m.then_snap.inits,
            else_snap: &m.else_snap.inits,
            then_guards: &m.then_snap.guards,
            else_guards: &m.else_snap.guards,
            then_truthy: m.then_truthy,
            else_truthy: m.else_truthy,
            then_flags: &m.then_snap.flags,
            else_flags: &m.else_snap.flags,
            then_writes: m.then_writes,
            else_writes: m.else_writes,
            then_term: m.then_term,
            else_term: m.else_term,
            branch_span: m.branch_span,
            cond_guards: m.cond_guards,
        });
        self.merge_branch_flags(
            &m.then_snap.flags,
            &m.else_snap.flags,
            m.then_term,
            m.else_term,
        );
    }

    /// Shared `?:` branch skeleton: lowers both arms, unifies the result
    /// type (arithmetic conversions / pointer rules as in C11 6.5.15) and
    /// threads the selected value through `res_slot` into the join block.
    /// `pre` carries the GNU omitted-middle condition slot: the truth arm
    /// then reads the already-evaluated `a` instead of re-lowering it.
    pub(super) fn lower_ternary_branches(
        &mut self,
        yes_expr: &Expr,
        no_expr: &Expr,
        span: &Range<usize>,
        pre: Option<(&Expr, usize, C11Type)>,
        facts: &ArmFacts<'_>,
    ) -> C11Result<C11Type> {
        let pre_facts = self.snapshot_value_facts();
        let pre_snap = self.snapshot_cond_branch();
        let pre_writes = self.snapshot_writes();
        let then_truthy_ctx = self.truthy_ctx(None, false, facts.yes_truthy);
        let else_truthy_ctx = self.truthy_ctx(None, false, facts.no_truthy);
        let (yes_blk, no_blk) = self.branch();
        let join = self.current_or_new(yes_blk.or(no_blk));
        self.current = yes_blk;
        let yes_for_rules = pre.as_ref().map_or(yes_expr, |(a, _, _)| *a);
        let saved_yes_truthy = self.truthy_locals.len();
        self.truthy_locals.extend(facts.yes_truthy.iter().cloned());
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
        let yes_snap = self.snapshot_cond_branch();
        let yes_writes = self.changed_writes(&pre_writes);

        self.current = no_blk;
        self.restore_cond_branch(&pre_snap);
        self.restore_value_facts(&pre_facts);
        let pre_else_writes = self.snapshot_writes();
        let saved_no_truthy = self.truthy_locals.len();
        self.truthy_locals.extend(facts.no_truthy.iter().cloned());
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
        let no_snap = self.snapshot_cond_branch();
        let no_writes = self.changed_writes(&pre_else_writes);
        if y_end.is_some() && n_end.is_some() {
            self.merge_value_fact_snaps(&yes_facts, &no_facts);
        } else if y_end.is_some() {
            self.restore_value_facts(&yes_facts);
        } else if n_end.is_some() {
            self.restore_value_facts(&no_facts);
        } else {
            self.restore_value_facts(&pre_facts);
        }
        self.merge_cond_branches(&CondMerge {
            then_snap: &yes_snap,
            else_snap: &no_snap,
            then_truthy: &then_truthy_ctx,
            else_truthy: &else_truthy_ctx,
            then_writes: &yes_writes,
            else_writes: &no_writes,
            then_term: y_end.is_none(),
            else_term: n_end.is_none(),
            branch_span: span,
            cond_guards: facts.cond_guards,
        });
        self.restore_cond_nulls(&no_snap);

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

//! Flag truthiness implications for uninitialized-local analysis.
//!
//! Host-tool code commonly uses a boolean flag set in the same branch that
//! initializes a value, then branches on the flag (`if (!seed_set)`).  When a
//! local integer/boolean flag is assigned a nonzero constant, remember every
//! currently-initialized local; a later branch where that flag is known
//! truthy then treats those locals as initialized.  The state is path
//! sensitive: `Zero` records a known-zero assignment, and branch snapshots
//! merge by keeping an implication only when every still-active path agrees.

use super::condition_mutation_fn::mutated_or_escaped_locals;
use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn record_flag_implication(&mut self, name: &str, rhs: &Expr) {
        if self.in_dead_state() {
            return;
        }
        let Some(loc) = self.find_local(name) else {
            return;
        };
        if loc.is_static_or_global
            || loc.quals.is_volatile
            || loc.quals.is_atomic
            || loc.ty.is_poisoned()
            || self.addressed.contains(name)
            || !self.var_resolves_to_local(name)
        {
            return;
        }
        if !(loc.ty.is_integer() || matches!(loc.ty.strip_aligned(), C11Type::Bool)) {
            return;
        }
        let value = match rhs {
            Expr::BoolLit(b, _) => Some(u8::from(*b)),
            Expr::Cast(_, inner, _) => match inner.as_ref() {
                Expr::IntLit(_, v, _) => Some(u8::from(*v != 0)),
                Expr::BoolLit(b, _) => Some(u8::from(*b)),
                _ => rhs.const_int_value(self.env).map(|v| u8::from(v != 0)),
            },
            _ => rhs.const_int_value(self.env).map(|v| u8::from(v != 0)),
        };
        if matches!(value, Some(0)) {
            self.flag_implies.insert(name.to_owned(), FlagState::Zero);
            return;
        }
        // A known-nonzero or non-constant assignment still reaches this point
        // only after evaluating the RHS, so every local currently initialized
        // remains initialized on any later path where the flag is truthy.
        // Non-constant RHS must replace stale implications rather than drop
        // them (arch/x86/kernel/apic/io_apic.c legacy/irq).
        let mut implied = Vec::new();
        let mut seen = BTreeSet::new();
        for sc in self.scopes.iter().rev() {
            for (n, l) in sc {
                if !seen.insert(n.clone()) {
                    continue;
                }
                if n == name
                    || l.is_static_or_global
                    || l.is_param
                    || l.ty.is_poisoned()
                    || l.init != InitState::Initialized
                {
                    continue;
                }
                implied.push((n.clone(), l.declaration.clone()));
            }
        }
        let state = if matches!(value, Some(1)) {
            FlagState::Truthy(implied)
        } else {
            FlagState::Implies(implied)
        };
        self.flag_implies.insert(name.to_owned(), state);
    }

    pub(super) fn apply_flag_implications(&mut self, cond: &Expr, cond_truth: bool) {
        if self.in_dead_state() {
            return;
        }
        let Some(flag) = self.positive_flag(cond, cond_truth) else {
            return;
        };
        if self.escaped_names().contains_name(&flag) {
            return;
        }
        let implied = match self.flag_implies.get(&flag).cloned() {
            Some(FlagState::Implies(implied)) | Some(FlagState::Truthy(implied)) => implied,
            _ => return,
        };
        for (name, decl) in implied {
            if let Some(loc) = self.find_local_mut(&name)
                && loc.declaration == decl
            {
                loc.init = InitState::Initialized;
                loc.init_guard.clear();
            }
        }
    }

    pub(super) fn snapshot_flags(&self) -> BTreeMap<String, FlagState> {
        self.flag_implies.clone()
    }

    pub(super) fn restore_flags(&mut self, snap: &BTreeMap<String, FlagState>) {
        self.flag_implies = snap.clone();
    }

    pub(super) fn merge_branch_flags(
        &mut self,
        then_flags: &BTreeMap<String, FlagState>,
        else_flags: &BTreeMap<String, FlagState>,
        then_term: bool,
        else_term: bool,
    ) {
        self.flag_implies = match (then_term, else_term) {
            (true, true) => BTreeMap::new(),
            (true, false) => else_flags.clone(),
            (false, true) => then_flags.clone(),
            (false, false) => merge_flag_maps(then_flags, else_flags),
        };
    }

    fn positive_flag(&self, cond: &Expr, truth: bool) -> Option<String> {
        match cond {
            Expr::Var(n, _) if truth && self.var_resolves_to_local(n) => Some(n.clone()),
            Expr::Unary(UnaryOp::Not, inner, _) => self.positive_flag(inner, !truth),
            Expr::Binary(BinOp::Ne, l, r, _) if truth => self.flag_vs_zero(l, r),
            Expr::Binary(BinOp::Ne, l, r, _) if !truth => None,
            Expr::Binary(BinOp::Eq, l, r, _) if !truth => self.flag_vs_zero(l, r),
            Expr::Binary(BinOp::And, l, r, _) if truth => self
                .positive_flag(l, true)
                .or_else(|| self.positive_flag(r, true)),
            _ => None,
        }
    }

    fn flag_vs_zero(&self, l: &Expr, r: &Expr) -> Option<String> {
        let zero = |e: &Expr| self.const_int_value_scoped(e) == Some(0);
        match (l, r) {
            (Expr::Var(n, _), e) | (e, Expr::Var(n, _))
                if zero(e) && self.var_resolves_to_local(n) =>
            {
                Some(n.clone())
            }
            _ => None,
        }
    }
}

fn merge_flag_maps(
    then_flags: &BTreeMap<String, FlagState>,
    else_flags: &BTreeMap<String, FlagState>,
) -> BTreeMap<String, FlagState> {
    let mut merged = BTreeMap::new();
    let keys: BTreeSet<&String> = then_flags.keys().chain(else_flags.keys()).collect();
    for key in keys {
        let then_state = then_flags.get(key);
        let else_state = else_flags.get(key);
        let state = match (then_state, else_state) {
            (Some(FlagState::Zero), Some(FlagState::Zero)) => Some(FlagState::Zero),
            (Some(FlagState::Truthy(a)), Some(FlagState::Truthy(b))) => {
                Some(FlagState::Truthy(common_implied(a, b)))
            }
            (Some(FlagState::Zero), Some(FlagState::Truthy(v)))
            | (Some(FlagState::Truthy(v)), Some(FlagState::Zero)) => {
                Some(FlagState::Implies(v.clone()))
            }
            (Some(FlagState::Zero), Some(FlagState::Implies(v)))
            | (Some(FlagState::Implies(v)), Some(FlagState::Zero)) => {
                Some(FlagState::Implies(v.clone()))
            }
            (Some(FlagState::Truthy(a)), Some(FlagState::Implies(b)))
            | (Some(FlagState::Implies(b)), Some(FlagState::Truthy(a))) => {
                Some(FlagState::Implies(common_implied(a, b)))
            }
            (Some(FlagState::Implies(a)), Some(FlagState::Implies(b))) => {
                Some(FlagState::Implies(common_implied(a, b)))
            }
            _ => None,
        };
        if let Some(state) = state {
            merged.insert(key.clone(), state);
        }
    }
    merged
}

fn common_implied(
    a: &[(String, Range<usize>)],
    b: &[(String, Range<usize>)],
) -> Vec<(String, Range<usize>)> {
    a.iter()
        .filter(|(n, d)| b.iter().any(|(bn, bd)| bn == n && bd == d))
        .cloned()
        .collect()
}

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn collect_truthy_when(&self, expr: &Expr, when_true: bool, out: &mut Vec<String>) {
        let unstable = mutated_or_escaped_locals(expr, self.tokens);
        self.collect_truthy_when_stable(expr, when_true, &unstable, out);
    }

    /// Truthiness facts may only mention locals whose value cannot change
    /// while `expr` is evaluated. A write or address escape anywhere in the
    /// expression invalidates facts derived from another operand (`!p || (p = 0)`).
    fn collect_truthy_when_stable(
        &self,
        expr: &Expr,
        when_true: bool,
        unstable: &BTreeSet<String>,
        out: &mut Vec<String>,
    ) {
        match expr {
            Expr::Unary(UnaryOp::Not, inner, _) => {
                self.collect_truthy_when_stable(inner, !when_true, unstable, out);
            }
            Expr::Binary(BinOp::And, l, r, _) if when_true => {
                self.collect_truthy_when_stable(l, true, unstable, out);
                self.collect_truthy_when_stable(r, true, unstable, out);
            }
            Expr::Binary(BinOp::Or, l, r, _) if !when_true => {
                self.collect_truthy_when_stable(l, false, unstable, out);
                self.collect_truthy_when_stable(r, false, unstable, out);
            }
            _ => {
                if let Expr::Var(name, _) = expr
                    && when_true
                    && !unstable.contains(name)
                    && self.var_resolves_to_local(name)
                    && !out.contains(name)
                {
                    out.push(name.clone());
                }
                if let Some(tag) = self.truth_tag(expr, when_true)
                    && !unstable.iter().any(|name| guard_mentions(&tag, name))
                    && !out.contains(&tag)
                {
                    out.push(tag);
                }
            }
        }
    }

    /// Canonical tag for a condition's truth, falling back to a span-keyed
    /// branch-path tag for compound conditions that `condition_key` cannot
    /// name (`i < q->n && ({ p = ...; 1; })`), so an assignment made in the
    /// short-circuit RHS stays guarded in the branch/loop body.
    pub(super) fn truth_tag(&self, expr: &Expr, when_true: bool) -> Option<String> {
        if let Some(tag) = self.condition_tag(expr, when_true) {
            return Some(tag);
        }
        let mut cur = expr;
        let mut truth = when_true;
        while let Expr::Unary(UnaryOp::Not, inner, _) = cur {
            truth = !truth;
            cur = inner;
        }
        let span = cur.span();
        Some(format!(
            "$cond:v:$u1_{}_{}_{}:T",
            span.start,
            span.end,
            if truth { 'T' } else { 'F' }
        ))
    }

    /// Canonical tag for a condition's value: repeated member conditions guard
    /// locals initialized on one side of an earlier `if` (dmaengine.h:1125).
    pub(super) fn condition_tag(&self, expr: &Expr, mut when_true: bool) -> Option<String> {
        let mut cur = expr;
        while let Expr::Unary(UnaryOp::Not, inner, _) = cur {
            when_true = !when_true;
            cur = inner;
        }
        self.condition_key(cur)
            .map(|k| format!("$cond:{k}:{}", if when_true { 'T' } else { 'F' }))
    }
}

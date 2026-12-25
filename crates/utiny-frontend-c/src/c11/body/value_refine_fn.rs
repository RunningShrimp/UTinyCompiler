//! Condition-driven scalar value-fact refinement and branch fact merge
//! (r18 card 56).

use super::condition_mutation_fn::mutated_or_escaped_locals;
use super::value_fact_fn::normalize_int_fact;
use super::*;

fn refine_existing(existing: ValueFact, learned: ValueFact) -> ValueFact {
    if learned == ValueFact::Unknown {
        return existing;
    }
    match (existing, learned) {
        (ValueFact::Unknown, l) => l,
        (ValueFact::Zero, ValueFact::Zero) => ValueFact::Zero,
        (ValueFact::NonZero, ValueFact::NonZero) => ValueFact::NonZero,
        (ValueFact::NonZero, ValueFact::Exact(v)) if v != 0 => ValueFact::Exact(v),
        (ValueFact::Exact(a), ValueFact::Exact(b)) if a == b => ValueFact::Exact(a),
        (ValueFact::Exact(a), ValueFact::NonZero) if a != 0 => ValueFact::Exact(a),
        (e, _) => e,
    }
}

fn coerce_learned_fact(ty: &C11Type, learned: ValueFact, env: &C11TypeEnv) -> ValueFact {
    let t = ty.strip_aligned();
    if matches!(t, C11Type::Bool) {
        return match learned {
            ValueFact::Exact(v) if v != 0 => ValueFact::Exact(1),
            ValueFact::NonZero => ValueFact::Exact(1),
            other => other,
        };
    }
    if t.is_integer() {
        return match learned {
            ValueFact::Exact(v) => normalize_int_fact(t, v, env),
            other => other,
        };
    }
    if matches!(t, C11Type::Pointer { .. } | C11Type::FuncPtr { .. }) {
        return match learned {
            ValueFact::Exact(0) => ValueFact::Zero,
            ValueFact::Exact(_) => ValueFact::Unknown,
            other => other,
        };
    }
    ValueFact::Unknown
}

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn refine_value_facts_for_condition(&mut self, cond: &Expr, truth: bool) {
        if self.value_fact_suspended() || self.in_dead_state() {
            return;
        }
        let unstable = mutated_or_escaped_locals(cond, self.tokens);
        self.refine_condition_rec(cond, truth, &unstable);
    }

    fn refine_condition_rec(&mut self, cond: &Expr, truth: bool, unstable: &BTreeSet<String>) {
        match cond {
            Expr::Unary(UnaryOp::Not, inner, _) => {
                self.refine_condition_rec(inner, !truth, unstable);
            }
            Expr::Binary(BinOp::And, l, r, _) if truth => {
                self.refine_condition_rec(l, true, unstable);
                self.refine_condition_rec(r, true, unstable);
            }
            Expr::Binary(BinOp::Or, l, r, _) if !truth => {
                self.refine_condition_rec(l, false, unstable);
                self.refine_condition_rec(r, false, unstable);
            }
            Expr::Var(name, _) if !unstable.contains(name) => {
                if !self.var_resolves_to_local(name) {
                    return;
                }
                let learned = if truth {
                    ValueFact::NonZero
                } else {
                    ValueFact::Zero
                };
                self.apply_learned_fact(name, learned);
            }
            Expr::Binary(
                op @ (BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge),
                l,
                r,
                _,
            ) => {
                let Some((name, op, value)) = self.refine_comparison(*op, l, r) else {
                    return;
                };
                if unstable.contains(&name) {
                    return;
                }
                let learned = match (op, truth) {
                    (BinOp::Eq, true) | (BinOp::Ne, false) => ValueFact::exact(value),
                    (BinOp::Eq, false) | (BinOp::Ne, true) if value == 0 => ValueFact::NonZero,
                    (BinOp::Lt, true) | (BinOp::Gt, true) if value == 0 => ValueFact::NonZero,
                    (BinOp::Le, false) | (BinOp::Ge, false) if value == 0 => ValueFact::NonZero,
                    _ => ValueFact::Unknown,
                };
                self.apply_learned_fact(&name, learned);
            }
            _ => {}
        }
    }

    fn refine_comparison(&self, op: BinOp, l: &Expr, r: &Expr) -> Option<(String, BinOp, i128)> {
        if let Expr::Var(name, _) = l
            && self.var_resolves_to_local(name)
            && let Some(value) = self.const_int_operand(r)
        {
            return Some((name.clone(), op, value));
        }
        if let Expr::Var(name, _) = r
            && self.var_resolves_to_local(name)
            && let Some(value) = self.const_int_operand(l)
        {
            let flipped = match op {
                BinOp::Lt => BinOp::Gt,
                BinOp::Le => BinOp::Ge,
                BinOp::Gt => BinOp::Lt,
                BinOp::Ge => BinOp::Le,
                other => other,
            };
            return Some((name.clone(), flipped, value));
        }
        None
    }

    fn apply_learned_fact(&mut self, name: &str, learned: ValueFact) {
        if learned == ValueFact::Unknown
            || self.value_fact_suspended()
            || self.in_dead_state()
            || self.addressed.contains(name)
        {
            return;
        }
        let (ty, existing) = {
            let Some(loc) = self.find_local(name) else {
                return;
            };
            if loc.init != InitState::Initialized
                || loc.is_static_or_global
                || loc.quals.is_volatile
                || loc.quals.is_atomic
                || !ValueFact::trackable(&loc.ty)
            {
                return;
            }
            (loc.ty.clone(), loc.value_fact)
        };
        let learned = coerce_learned_fact(&ty, learned, self.env);
        let merged = refine_existing(existing, learned);
        if let Some(loc) = self.find_local_mut(name) {
            loc.value_fact = merged;
        }
    }

    pub(super) fn snapshot_value_facts(&self) -> Vec<BTreeMap<String, ValueFact>> {
        self.scopes
            .iter()
            .map(|sc| sc.iter().map(|(k, v)| (k.clone(), v.value_fact)).collect())
            .collect()
    }

    pub(super) fn restore_value_facts(&mut self, snap: &[BTreeMap<String, ValueFact>]) {
        for (sc, saved) in self.scopes.iter_mut().zip(snap.iter()) {
            for (k, fact) in saved {
                if let Some(loc) = sc.get_mut(k) {
                    loc.value_fact = *fact;
                }
            }
        }
    }

    pub(super) fn merge_value_fact_snaps(
        &mut self,
        a: &[BTreeMap<String, ValueFact>],
        b: &[BTreeMap<String, ValueFact>],
    ) {
        for (idx, sc) in self.scopes.iter_mut().enumerate() {
            let (Some(am), Some(bm)) = (a.get(idx), b.get(idx)) else {
                continue;
            };
            for (k, loc) in sc.iter_mut() {
                let fa = am.get(k).copied().unwrap_or(loc.value_fact);
                let fb = bm.get(k).copied().unwrap_or(loc.value_fact);
                loc.value_fact = fa.join(fb);
            }
        }
    }
}

//! r18-K1: use pointer origins inside a branch whose condition complements
//! one of an origin's assignment guards, and promote `MaybeInit` locals that
//! every surviving origin implies initialized.

use super::pointer_origin_interval_fn::{
    Interval, flip_op, intervals_complement, nonzero_set, op_intervals, zero_set,
};
use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn apply_pointer_origin_proofs(&mut self, cond: &Expr, verdict: bool) {
        if !self.origin_proofs_enabled || self.in_dead_state() || self.conditional_expr_depth > 0 {
            return;
        }
        let active = self.origin_guard_facts_for(cond, verdict);
        if active.is_empty() {
            return;
        }
        let candidates = self.truthy_pointer_candidates(&active);
        for name in candidates {
            self.prove_from_pointer_origin(&name, &active);
        }
    }

    fn truthy_pointer_candidates(&self, facts: &[OriginFact]) -> Vec<String> {
        let mut out = Vec::new();
        for fact in facts {
            let Some(parsed) = parse_cond_tag(&fact.tag) else {
                continue;
            };
            let truthy = match &parsed.cmp {
                None => parsed.truth,
                Some((op, value)) if parsed.truth => *op == "ne" && *value == 0,
                Some((op, value)) => *op == "eq" && *value == 0,
            };
            if truthy && !out.contains(&parsed.name) {
                out.push(parsed.name);
            }
        }
        out
    }

    fn prove_from_pointer_origin(&mut self, x: &str, active: &[OriginFact]) {
        let Some(xloc) = self.find_local(x) else {
            return;
        };
        if xloc.init != InitState::Initialized
            || xloc.conditional_init
            || xloc.origins.is_empty()
            || !self.pointer_origin_eligible(x, &xloc)
        {
            return;
        }
        let mut kept: Vec<ValueOrigin> = Vec::new();
        for origin in &xloc.origins {
            let facts: Vec<OriginFact> = origin
                .guard_facts
                .iter()
                .filter(|fact| self.origin_fact_refs_valid(fact))
                .cloned()
                .collect();
            let eliminated = facts.iter().any(|guard| {
                active
                    .iter()
                    .any(|act| self.origin_tags_are_complementary(&guard.tag, &act.tag))
            });
            if !eliminated {
                kept.push(ValueOrigin {
                    guard_facts: facts,
                    implied_init: origin.implied_init.clone(),
                });
            }
        }
        if kept.is_empty() {
            return;
        }
        let mut seen = BTreeSet::new();
        let mut targets = Vec::new();
        for sc in self.scopes.iter().rev() {
            for (name, loc) in sc {
                if !seen.insert(name.clone())
                    || name == x
                    || loc.is_param
                    || loc.is_static_or_global
                    || loc.quals.is_volatile
                    || loc.quals.is_atomic
                    || loc.ty.is_poisoned()
                    || loc.is_stack_cell
                    || loc.conditional_init
                    || loc.init != InitState::MaybeInit
                    || self.addressed.contains(name)
                    || self.guard_escapes.contains_name(name)
                    || !self.var_resolves_to_local(name)
                {
                    continue;
                }
                let implied_all = kept.iter().all(|origin| {
                    origin
                        .implied_init
                        .iter()
                        .any(|(n, d)| n == name && d == &loc.declaration)
                });
                if implied_all {
                    targets.push((name.clone(), loc.declaration.clone()));
                }
            }
        }
        for (name, declaration) in targets {
            if let Some(loc) = self.find_local_mut(&name)
                && loc.declaration == declaration
                && loc.init == InitState::MaybeInit
            {
                loc.init = InitState::Initialized;
                loc.init_guard.clear();
            }
        }
    }

    fn origin_tags_are_complementary(&self, a: &str, b: &str) -> bool {
        let Some(pa) = parse_cond_tag(a) else {
            return false;
        };
        let Some(pb) = parse_cond_tag(b) else {
            return false;
        };
        if pa.name != pb.name {
            return false;
        }
        let Some(sa) = self.tag_interval_set(&pa) else {
            return false;
        };
        let Some(sb) = self.tag_interval_set(&pb) else {
            return false;
        };
        intervals_complement(&sa, &sb)
    }

    fn tag_interval_set(&self, parsed: &ParsedCondTag) -> Option<Vec<Interval>> {
        let loc = self.find_local(&parsed.name)?;
        if !self.var_resolves_to_local(&parsed.name) {
            return None;
        }
        let ty = loc.ty.strip_aligned();
        match &parsed.cmp {
            None => {
                if !(ty.is_integer() || ty.is_pointer_or_func()) {
                    return None;
                }
                Some(if parsed.truth {
                    nonzero_set()
                } else {
                    zero_set()
                })
            }
            Some((op, value)) => {
                let eff_op = if parsed.truth { *op } else { flip_op(op) };
                if matches!(ty, C11Type::Pointer { .. } | C11Type::FuncPtr { .. }) {
                    if !matches!(eff_op, "eq" | "ne") || *value != 0 {
                        return None;
                    }
                    return Some(if eff_op == "eq" {
                        zero_set()
                    } else {
                        nonzero_set()
                    });
                }
                if matches!(ty, C11Type::Bool) {
                    return Some(op_intervals(eff_op, *value));
                }
                if !ty.is_integer() {
                    return None;
                }
                let (_, signed) = ty.int_info(self.env)?;
                if !signed && *value < 0 {
                    return None;
                }
                Some(op_intervals(eff_op, *value))
            }
        }
    }
}

//! r18-c66: persistent truthiness facts across terminating early-exit
//! branches, plus sound conditional-init guard preservation across nested
//! branch merges (`huge` in `mm/mm_init.c`).
//!
//! `flow_truthy` is a separate linear fact list from the expression-scoped
//! `truthy_locals`: it holds only plain local names and simple local
//! condition tags (`$cond:v:<name>:T/F`), filtered so writes, address
//! escapes, and scope exits invalidate or drop them.

use super::loop_init_fn::LoopCarry;
use super::predicate_loop_fn::loop_carry_writes;
use super::*;

/// Inputs for updating `flow_truthy` after an `if`/`else` merge.
pub(super) struct IfFlowInput<'a> {
    pub(super) then_flow: &'a [String],
    pub(super) else_flow: &'a [String],
    pub(super) then_truthy: &'a [String],
    pub(super) else_truthy: &'a [String],
    pub(super) then_writes: &'a BTreeSet<String>,
    pub(super) else_writes: &'a BTreeSet<String>,
    pub(super) const_cond: Option<i128>,
    pub(super) has_else: bool,
    pub(super) then_term: bool,
    pub(super) else_term: bool,
    pub(super) has_continuation: bool,
}

/// Condition guards are normally one `$cond:` tag; nested-branch preservation
/// may conjoin a branch discriminator with `&` (all segments must hold).
pub(super) fn guard_segments(guard: &str) -> impl Iterator<Item = &str> {
    guard.split('&')
}

pub(super) fn guard_matches_facts(guard: &str, mut active: impl FnMut(&str) -> bool) -> bool {
    let mut any = false;
    for seg in guard_segments(guard) {
        if seg.is_empty() || !active(seg) {
            return false;
        }
        any = true;
    }
    any
}

/// Local named by a positive simple guard/fact segment (plain name or
/// `$cond:v:<name>:T`); negative/memory/field/comparison keys return `None`.
pub(super) fn flow_positive_fact_name(fact: &str) -> Option<&str> {
    let name = if let Some(rest) = fact.strip_prefix("$cond:v:") {
        rest.strip_suffix(":T")?
    } else if fact.contains(':') || fact.starts_with('$') {
        return None;
    } else {
        fact
    };
    is_flow_ident(name).then_some(name)
}

pub(super) fn flow_fact_name(fact: &str) -> Option<&str> {
    let name = if let Some(rest) = fact.strip_prefix("$cond:v:") {
        rest.strip_suffix(":T")
            .or_else(|| rest.strip_suffix(":F"))?
    } else if let Some(rest) = fact.strip_prefix("$cond:p:") {
        let rest = rest
            .strip_suffix(":T")
            .or_else(|| rest.strip_suffix(":F"))?;
        let (_fn_name, arg) = rest.split_once(':')?;
        arg.strip_prefix("v:")?
    } else if fact.contains(':') || fact.starts_with('$') {
        return None;
    } else {
        fact
    };
    is_flow_ident(name).then_some(name)
}

fn is_flow_ident(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn flow_fact_allowed(&self, fact: &str) -> bool {
        let Some(name) = flow_fact_name(fact) else {
            return false;
        };
        if !self.var_resolves_to_local(name) {
            return false;
        }
        let Some(loc) = self.find_local(name) else {
            return false;
        };
        !loc.is_static_or_global
            && !loc.quals.is_volatile
            && !loc.quals.is_atomic
            && !loc.ty.is_poisoned()
            && !self.addressed.contains(name)
            && !self.escaped_names().contains_name(name)
            && !(fact.starts_with("$cond:p:") && self.name_written_in_any_loop(name))
    }

    pub(super) fn flow_usable_local_names(&self, escaped: &GuardEscapes) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut out = BTreeSet::new();
        for sc in self.scopes.iter().rev() {
            for (name, loc) in sc {
                if !seen.insert(name.clone()) {
                    continue;
                }
                if !loc.is_static_or_global
                    && !loc.quals.is_volatile
                    && !loc.quals.is_atomic
                    && !loc.ty.is_poisoned()
                    && !self.addressed.contains(name)
                    && !escaped.contains_name(name)
                {
                    out.insert(name.clone());
                }
            }
        }
        out
    }

    pub(super) fn push_flow_fact(&mut self, fact: &str) {
        if self.flow_fact_allowed(fact) && !self.flow_truthy.iter().any(|f| f == fact) {
            self.flow_truthy.push(fact.to_owned());
        }
    }

    pub(super) fn extend_flow_facts(&mut self, facts: &[String]) {
        for fact in facts {
            self.push_flow_fact(fact);
        }
    }

    pub(super) fn invalidate_flow_facts(&mut self, name: &str) {
        self.flow_truthy.retain(|g| !guard_mentions(g, name));
    }

    pub(super) fn invalidate_lvalue_flow(&mut self, lhs: &Expr) {
        if self.in_dead_state() {
            return;
        }
        if let Some(name) = flow_write_root(lhs) {
            self.invalidate_flow_facts(name);
        }
    }

    fn flow_fact_active(&self, fact: &str) -> bool {
        if self.loop_control_depth > 0 || !self.flow_truthy.iter().any(|f| f == fact) {
            return false;
        }
        let Some(name) = flow_fact_name(fact) else {
            return false;
        };
        if !self.var_resolves_to_local(name) {
            return false;
        }
        let Some(loc) = self.find_local(name) else {
            return false;
        };
        !loc.is_static_or_global
            && !loc.quals.is_volatile
            && !loc.quals.is_atomic
            && !loc.ty.is_poisoned()
            && !self.addressed.contains(name)
            && !(fact.starts_with("$cond:p:") && self.name_written_in_any_loop(name))
    }

    pub(super) fn flow_plain_truthy(&self, name: &str) -> bool {
        self.flow_truthy.iter().any(|f| f == name) && self.flow_fact_active(name)
    }

    pub(super) fn guard_active(&self, guard: &str) -> bool {
        guard_matches_facts(guard, |seg| {
            self.guard_locals_allowed(seg)
                && (self.truthy_locals.iter().any(|t| t == seg) || self.flow_fact_active(seg))
        })
    }

    pub(super) fn merge_if_flow(&mut self, m: &IfFlowInput<'_>) {
        if !m.has_continuation {
            self.flow_truthy.clear();
            return;
        }
        let escaped = self.escaped_names();
        let then_blocked = escaped.with_writes(m.then_writes);
        let else_blocked = escaped.with_writes(m.else_writes);
        if let Some(cv) = m.const_cond {
            let live_then = cv != 0;
            let live_term = if live_then {
                m.then_term
            } else {
                m.has_else && m.else_term
            };
            if live_term {
                self.flow_truthy.clear();
            } else {
                let (flow, truthy, blocked) = if live_then {
                    (m.then_flow, m.then_truthy, &then_blocked)
                } else {
                    (m.else_flow, m.else_truthy, &else_blocked)
                };
                self.replace_flow_facts(flow, blocked);
                self.extend_unblocked_flow_facts(truthy, blocked);
            }
            return;
        }
        match (m.then_term, m.else_term) {
            (true, true) => self.flow_truthy.clear(),
            (true, false) => {
                self.replace_flow_facts(m.else_flow, &else_blocked);
                self.extend_unblocked_flow_facts(m.else_truthy, &else_blocked);
            }
            (false, true) => {
                self.replace_flow_facts(m.then_flow, &then_blocked);
                self.extend_unblocked_flow_facts(m.then_truthy, &then_blocked);
            }
            (false, false) => {
                let blocked = then_blocked.with_writes(m.else_writes);
                self.flow_truthy = m
                    .then_flow
                    .iter()
                    .filter(|f| m.else_flow.contains(f) && !blocked.blocks_guard(f))
                    .cloned()
                    .collect();
            }
        }
    }

    fn replace_flow_facts(&mut self, flow: &[String], blocked: &GuardEscapes) {
        self.flow_truthy = flow
            .iter()
            .filter(|f| !blocked.blocks_guard(f))
            .cloned()
            .collect();
    }

    fn extend_unblocked_flow_facts(&mut self, facts: &[String], blocked: &GuardEscapes) {
        for fact in facts {
            if !blocked.blocks_guard(fact) {
                self.push_flow_fact(fact);
            }
        }
    }

    pub(super) fn finish_loop_flow(
        &mut self,
        pre: &[String],
        breaks: &[Vec<String>],
        continues: &[Vec<String>],
        carry: &LoopCarry,
    ) {
        self.record_loop_written_locals(carry);
        let tokens = self.tokens;
        self.flow_truthy.retain(|f| {
            let loop_stable = !f.starts_with("$cond:p:")
                || flow_fact_name(f).is_none_or(|name| !loop_carry_writes(tokens, carry, name));
            loop_stable
                && pre.contains(f)
                && breaks.iter().all(|snap| snap.contains(f))
                && continues.iter().all(|snap| snap.contains(f))
        });
    }

    pub(super) fn reset_flow_to(&mut self, base: &[String]) {
        self.flow_truthy = base.to_vec();
    }

    pub(super) fn close_switch_flow_region(&mut self, base: &mut Vec<String>) {
        base.retain(|f| self.flow_truthy.contains(f));
    }
}

fn flow_write_root(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Var(name, _) => Some(name),
        Expr::Field(base, _, _) | Expr::Index(base, _, _) => flow_write_root(base),
        _ => None,
    }
}

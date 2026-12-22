//! r18-c66: persistent truthiness facts across terminating early-exit
//! branches, plus sound conditional-init guard preservation across nested
//! branch merges (`huge` in `mm/mm_init.c`).
//!
//! `flow_truthy` is a separate linear fact list from the expression-scoped
//! `truthy_locals`: it holds only plain local names and simple local
//! condition tags (`$cond:v:<name>:T/F`), filtered so writes, address
//! escapes, and scope exits invalidate or drop them.

use super::*;

/// Inputs for updating `flow_truthy` after an `if`/`else` merge.
pub(super) struct IfFlowInput<'a> {
    pub(super) then_flow: &'a [String],
    pub(super) else_flow: &'a [String],
    pub(super) then_truthy: &'a [String],
    pub(super) else_truthy: &'a [String],
    pub(super) const_cond: Option<i128>,
    pub(super) has_else: bool,
    pub(super) then_term: bool,
    pub(super) else_term: bool,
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
fn flow_positive_fact_name(fact: &str) -> Option<&str> {
    let name = if let Some(rest) = fact.strip_prefix("$cond:v:") {
        rest.strip_suffix(":T")?
    } else if fact.contains(':') || fact.starts_with('$') {
        return None;
    } else {
        fact
    };
    is_flow_ident(name).then_some(name)
}

fn flow_fact_name(fact: &str) -> Option<&str> {
    let name = if let Some(rest) = fact.strip_prefix("$cond:v:") {
        rest.strip_suffix(":T")
            .or_else(|| rest.strip_suffix(":F"))?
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
        let Some(loc) = self.find_local(name) else {
            return false;
        };
        !loc.is_static_or_global
            && !loc.quals.is_volatile
            && !loc.quals.is_atomic
            && !loc.ty.is_poisoned()
            && !self.addressed.contains(name)
            && !self.escaped_names().contains_name(name)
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
        let Some(loc) = self.find_local(name) else {
            return false;
        };
        !loc.is_static_or_global
            && !loc.quals.is_volatile
            && !loc.quals.is_atomic
            && !loc.ty.is_poisoned()
            && !self.addressed.contains(name)
    }

    pub(super) fn flow_plain_truthy(&self, name: &str) -> bool {
        self.flow_truthy.iter().any(|f| f == name) && self.flow_fact_active(name)
    }

    pub(super) fn guard_active(&self, guard: &str) -> bool {
        guard_matches_facts(guard, |seg| {
            self.truthy_locals.iter().any(|t| t == seg) || self.flow_fact_active(seg)
        })
    }

    pub(super) fn merge_if_flow(&mut self, m: &IfFlowInput<'_>) {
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
                self.flow_truthy = if live_then {
                    m.then_flow.to_vec()
                } else {
                    m.else_flow.to_vec()
                };
                let truthy = if live_then {
                    m.then_truthy
                } else {
                    m.else_truthy
                };
                self.extend_flow_facts(truthy);
            }
            return;
        }
        match (m.then_term, m.else_term) {
            (true, true) => self.flow_truthy.clear(),
            (true, false) => {
                self.flow_truthy = m.else_flow.to_vec();
                self.extend_flow_facts(m.else_truthy);
            }
            (false, true) => {
                self.flow_truthy = m.then_flow.to_vec();
                self.extend_flow_facts(m.then_truthy);
            }
            (false, false) => {
                self.flow_truthy = m
                    .then_flow
                    .iter()
                    .filter(|f| m.else_flow.contains(f))
                    .cloned()
                    .collect();
            }
        }
    }

    pub(super) fn finish_loop_flow(
        &mut self,
        pre: &[String],
        breaks: &[Vec<String>],
        continues: &[Vec<String>],
    ) {
        self.flow_truthy.retain(|f| {
            pre.contains(f)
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

pub(super) fn preserved_uninit_guards(
    ti: InitState,
    ei: InitState,
    tg: Option<&Vec<String>>,
    eg: Option<&Vec<String>>,
    then_flags: &BTreeMap<String, FlagState>,
    else_flags: &BTreeMap<String, FlagState>,
    usable: &BTreeSet<String>,
) -> Vec<String> {
    if ti == InitState::MaybeInit && ei == InitState::Uninitialized {
        preserved_uninit_guards_one(tg, then_flags, else_flags, usable)
    } else if ei == InitState::MaybeInit && ti == InitState::Uninitialized {
        preserved_uninit_guards_one(eg, else_flags, then_flags, usable)
    } else {
        Vec::new()
    }
}

fn flow_write_root(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Var(name, _) => Some(name),
        Expr::Field(base, _, _) | Expr::Index(base, _, _) => flow_write_root(base),
        _ => None,
    }
}

fn preserved_uninit_guards_one(
    guarded: Option<&Vec<String>>,
    init_flags: &BTreeMap<String, FlagState>,
    uninit_flags: &BTreeMap<String, FlagState>,
    usable: &BTreeSet<String>,
) -> Vec<String> {
    let Some(guards) = guarded else {
        return Vec::new();
    };
    let discriminator = init_flags.iter().find_map(|(name, state)| {
        matches!(state, FlagState::Truthy(_))
            .then_some(name)
            .filter(|name| {
                matches!(uninit_flags.get(*name), Some(FlagState::Zero)) && usable.contains(*name)
            })
    });
    let mut out = Vec::new();
    for guard in guards {
        let excluded = guard_segments(guard).any(|seg| {
            flow_positive_fact_name(seg).is_some_and(|name| {
                matches!(uninit_flags.get(name), Some(FlagState::Zero)) && usable.contains(name)
            })
        });
        let kept = if excluded {
            Some(guard.clone())
        } else {
            discriminator.map(|name| format!("{guard}&$cond:v:{name}:T"))
        };
        if let Some(g) = kept
            && !out.iter().any(|existing| existing == &g)
        {
            out.push(g);
        }
    }
    out
}

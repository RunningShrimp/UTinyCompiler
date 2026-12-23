//! r18-c84: scrub stale edge/flow state captured inside a loop.
//!
//! A `goto`, `asm goto`, `break`, or `continue` snapped inside a loop can be
//! reached on a later iteration after the loop body/condition/post wrote one
//! of its locals.  Before such a snapshot is merged across the loop, drop
//! every null/value fact and guard that names a local written by any active
//! loop.  The written set is captured per active loop (nested loops unioned)
//! and carried on the edge snapshot so label merges outside the loop still
//! know which names were scrubbed.

use super::guard_snapshot_fn::guard_referenced_locals;
use super::predicate_guard_fn::PathFacts;
use super::shadow_save_fn::ShadowSave;
use super::*;

/// Names directly written or address-taken in one loop's body/control/post.
/// Writes to a binding declared inside the loop (an inner block or nested
/// `for` header shadow) are resolved to that inner binding and do not mark an
/// outer same-named local as loop-written.
pub(super) fn loop_carry_written_names(
    tokens: &[Token],
    carry: &LoopCarry,
    env: &C11TypeEnv,
) -> BTreeSet<String> {
    super::loop_write_scope_fn::loop_carry_written_names(tokens, carry, env)
}

/// Predicate-only guard segment (`$cond:p:<fn>:...`) from a summarized call.
pub(super) fn guard_has_predicate_segment(guard: &str) -> bool {
    guard.split('&').any(|seg| seg.starts_with("$cond:p:"))
}

/// True when `guard` mentions any name in `scrub` (`p`, `$cond:v:p:T`,
/// `$cond:p:fn:v:p:T`, nested field/deref/comparison keys included).
pub(super) fn guard_refs_scrub(guard: &str, scrub: &BTreeSet<String>) -> bool {
    !scrub.is_empty()
        && (guard_referenced_locals(guard)
            .iter()
            .any(|name| scrub.contains(*name))
            || scrub.iter().any(|name| guard_mentions(guard, name)))
}

/// True when a flow fact mentions any name in `scrub`.
pub(super) fn fact_refs_scrub(fact: &str, scrub: &BTreeSet<String>) -> bool {
    guard_refs_scrub(fact, scrub)
}

fn innermost_layers(scopes: &[BTreeMap<String, Local>]) -> BTreeMap<String, usize> {
    let mut layers = BTreeMap::new();
    for (idx, scope) in scopes.iter().enumerate() {
        for name in scope.keys() {
            layers.insert(name.clone(), idx);
        }
    }
    layers
}

pub(super) fn scrub_state(scopes: &mut [BTreeMap<String, Local>], scrub: &BTreeSet<String>) {
    if scrub.is_empty() {
        return;
    }
    let innermost = innermost_layers(scopes);
    for (idx, sc) in scopes.iter_mut().enumerate() {
        for (name, loc) in sc.iter_mut() {
            // Only summarized-predicate guards are pre-loop path facts that
            // the loop body/header can invalidate; ordinary value/comparison
            // guards stay in place (r18-c85).
            loc.init_guard.retain(|guard| {
                !(guard_has_predicate_segment(guard) && guard_refs_scrub(guard, scrub))
            });
            if scrub.contains(name) && innermost.get(name) == Some(&idx) && !loc.is_static_or_global
            {
                loc.definitely_null = false;
                loc.value_fact = ValueFact::Unknown;
                loc.null_assign_span = None;
            }
        }
    }
}

pub(super) fn scrub_init_snap(
    snap: &mut [BTreeMap<String, InitSnapEntry>],
    scrub: &BTreeSet<String>,
) {
    if scrub.is_empty() {
        return;
    }
    let mut innermost: BTreeMap<String, usize> = BTreeMap::new();
    for (idx, map) in snap.iter().enumerate() {
        for name in map.keys() {
            innermost.insert(name.clone(), idx);
        }
    }
    for (idx, map) in snap.iter_mut().enumerate() {
        for (name, entry) in map.iter_mut() {
            if scrub.contains(name) && innermost.get(name) == Some(&idx) {
                entry.1 = false;
                entry.2 = ValueFact::Unknown;
            }
        }
    }
}

pub(super) fn scrub_guards(guards: &mut [BTreeMap<String, Vec<String>>], scrub: &BTreeSet<String>) {
    if scrub.is_empty() {
        return;
    }
    for scope in guards.iter_mut() {
        for list in scope.values_mut() {
            list.retain(|guard| !guard_refs_scrub(guard, scrub));
        }
    }
}

pub(super) fn scrub_path_facts(facts: &mut PathFacts, scrub: &BTreeSet<String>) {
    if scrub.is_empty() {
        return;
    }
    facts.facts.retain(|fact| !fact_refs_scrub(fact, scrub));
    facts.bindings.retain(|name, _| !scrub.contains(name));
}

pub(super) fn scrub_flow_facts(facts: &mut Vec<String>, scrub: &BTreeSet<String>) {
    if scrub.is_empty() {
        return;
    }
    facts.retain(|fact| !fact_refs_scrub(fact, scrub));
}

pub(super) fn scrub_shadow_saves(
    saves: &mut [BTreeMap<String, ShadowSave>],
    scrub: &BTreeSet<String>,
) {
    if scrub.is_empty() {
        return;
    }
    for layer in saves.iter_mut() {
        layer.retain(|name, save| !scrub.contains(name) && !scrub.contains(&save.outer.name));
        for save in layer.values_mut() {
            save.guards.retain(|g| {
                !scrub.contains(&g.local_name)
                    && !guard_refs_scrub(&g.guard, scrub)
                    && g.cond_locals.iter().all(|r| !scrub.contains(&r.name))
            });
            save.flow_facts.retain(|fact| !fact_refs_scrub(fact, scrub));
            save.truthy_facts
                .retain(|fact| !fact_refs_scrub(fact, scrub));
            if let Some(state) = &mut save.flag_state {
                match state {
                    FlagState::Zero => {}
                    FlagState::Truthy(list) | FlagState::Implies(list) => {
                        list.retain(|(name, _)| !scrub.contains(name));
                    }
                }
            }
            save.implied
                .retain(|imp| !scrub.contains(&imp.implied.0) && !scrub.contains(&imp.flag_name));
        }
    }
}

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Written names of the innermost active real loop only. Used when
    /// entering that loop: guards established inside an enclosing loop body
    /// are not pre-loop state for an inner macro pseudo-loop (`do { ... }
    /// while (0)`), while the enclosing loop already pruned its own pre-loop
    /// references on entry.
    pub(super) fn innermost_loop_written_names(&self) -> BTreeSet<String> {
        let Some(ctx) = self.loops.last() else {
            return BTreeSet::new();
        };
        if ctx.is_switch {
            return BTreeSet::new();
        }
        loop_carry_written_names(self.tokens, &ctx.carry, self.env)
    }

    /// Union of locally written names across every active real loop.
    pub(super) fn active_loop_written_names(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for ctx in &self.loops {
            if ctx.is_switch {
                continue;
            }
            out.extend(loop_carry_written_names(self.tokens, &ctx.carry, self.env));
        }
        out
    }
}

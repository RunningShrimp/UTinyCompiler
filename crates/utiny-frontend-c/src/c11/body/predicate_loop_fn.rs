//! r18-c82: loop-carried predicate guard/fact invalidation.
//!
//! Predicate guards and path facts captured before a loop are not invariants
//! when the loop body or header can write one of their locals.  The loop body
//! token range (captured in `LoopCarry`) is checked with the same direct-write
//! scanner used by the first-iteration proof, so casts, field writes, calls
//! and direct writes all conservatively drop stale predicate state.

use super::flow_facts_fn::flow_fact_name;
use super::guard_snapshot_fn::guard_referenced_locals;
use super::loop_first_iter_fn::range_writes_name;
use super::loop_init_fn::LoopCarry;
use super::predicate_guard_fn::PathFacts;
use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn path_fact_stable(&self, fact: &str) -> bool {
        self.flow_fact_allowed(fact)
            && flow_fact_name(fact).is_none_or(|name| !self.name_written_in_any_loop(name))
    }

    pub(super) fn filter_path_facts(&self, mut facts: PathFacts) -> PathFacts {
        if self.loops.iter().any(|ctx| !ctx.is_switch) {
            facts.facts.retain(|fact| self.path_fact_stable(fact));
        }
        facts
    }

    /// Drops predicate guards restored by goto-edge snapshots when the label
    /// is inside a loop that can write one of the guard's locals.
    pub(super) fn filter_loop_predicate_guards(
        &self,
        paths: &mut [Vec<BTreeMap<String, Vec<String>>>],
    ) {
        for path in paths {
            for scope in path {
                for list in scope.values_mut() {
                    list.retain(|guard| {
                        !guard_has_predicate_segment(guard)
                            || !guard_referenced_locals(guard)
                                .iter()
                                .any(|name| self.name_written_in_any_loop(name))
                    });
                }
            }
        }
    }

    pub(super) fn name_written_in_enclosing_loop(&self, name: &str) -> bool {
        self.loops
            .iter()
            .filter(|ctx| !ctx.is_switch)
            .any(|ctx| loop_carry_writes(self.tokens, &ctx.carry, name))
    }

    pub(super) fn name_written_in_any_loop(&self, name: &str) -> bool {
        self.loop_written_locals.contains(name) || self.name_written_in_enclosing_loop(name)
    }

    pub(super) fn record_loop_written_locals(&mut self, carry: &LoopCarry) {
        let tokens = self.tokens;
        let names: BTreeSet<String> = self
            .scopes
            .iter()
            .flat_map(|sc| sc.keys().cloned())
            .collect();
        for name in names {
            if loop_carry_writes(tokens, carry, &name) {
                self.loop_written_locals.insert(name);
            }
        }
    }

    /// Predicate guards/facts captured before a loop cannot be trusted after
    /// an iteration that writes one of their locals. Drop them at loop entry;
    /// guards and facts re-derived inside the body remain usable.
    pub(super) fn prune_loop_predicate_state(&mut self) {
        let mut stale = BTreeSet::new();
        for sc in &self.scopes {
            for loc in sc.values() {
                for g in &loc.init_guard {
                    if !guard_has_predicate_segment(g) {
                        continue;
                    }
                    for name in guard_referenced_locals(g) {
                        if self.name_written_in_any_loop(name) {
                            stale.insert(name.to_owned());
                        }
                    }
                }
            }
        }
        for fact in &self.flow_truthy {
            if is_predicate_fact(fact)
                && let Some(name) = flow_fact_name(fact)
                && self.name_written_in_any_loop(name)
            {
                stale.insert(name.to_owned());
            }
        }
        if stale.is_empty() {
            return;
        }
        for sc in &mut self.scopes {
            for loc in sc.values_mut() {
                loc.init_guard.retain(|g| {
                    !guard_has_predicate_segment(g)
                        || !guard_referenced_locals(g)
                            .iter()
                            .any(|name| stale.contains(*name))
                });
            }
        }
        self.flow_truthy.retain(|fact| {
            !is_predicate_fact(fact)
                || !flow_fact_name(fact).is_some_and(|name| stale.contains(name))
        });
    }
}

fn guard_has_predicate_segment(guard: &str) -> bool {
    guard.split('&').any(|seg| seg.starts_with("$cond:p:"))
}

fn is_predicate_fact(fact: &str) -> bool {
    fact.starts_with("$cond:p:")
}

pub(super) fn loop_carry_writes(tokens: &[Token], carry: &LoopCarry, name: &str) -> bool {
    carry
        .scan_range
        .is_some_and(|range| range_writes_name(tokens, range, name))
        || carry
            .control_token_range
            .is_some_and(|range| range_writes_name(tokens, range, name))
}

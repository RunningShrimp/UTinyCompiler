//! r18-c82: loop-carried predicate guard/fact invalidation.
//!
//! Predicate guards and path facts captured before a loop are not invariants
//! when the loop body or header can write one of their locals.  The loop body
//! token range (captured in `LoopCarry`) is checked with the same direct-write
//! scanner used by the first-iteration proof, so casts, field writes, calls
//! and direct writes all conservatively drop stale predicate state.

use super::flow_facts_fn::flow_fact_name;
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

    /// Drops guards carried by label-merge snapshots when the label is inside
    /// an active loop that can write one of the guard's locals.
    pub(super) fn filter_loop_predicate_guards(
        &self,
        paths: &mut [Vec<BTreeMap<String, Vec<String>>>],
    ) {
        let scrub = self.active_loop_written_names();
        if scrub.is_empty() {
            return;
        }
        for path in paths {
            super::loop_edge_scrub_fn::scrub_guards(path, &scrub);
        }
    }

    pub(super) fn name_written_in_enclosing_loop(&self, name: &str) -> bool {
        self.loops.iter().filter(|ctx| !ctx.is_switch).any(|ctx| {
            super::loop_write_scope_fn::loop_carry_written_names(
                self.tokens,
                &ctx.carry,
                &*self.env,
            )
            .contains(name)
        })
    }

    pub(super) fn name_written_in_any_loop(&self, name: &str) -> bool {
        self.name_written_in_enclosing_loop(name)
    }

    /// A loop can change any local its body/header/post writes.  The loop
    /// body's linear lowering state is not a valid post-loop guarantee for
    /// zero-trip / skipped paths, so drop null/nonzero value facts for those
    /// locals when the loop exits.  Only the innermost visible binding is
    /// reset: an inner shadowing loop never corrupts the outer variable.
    pub(super) fn reset_loop_written_values(&mut self, carry: &LoopCarry) {
        let written =
            super::loop_write_scope_fn::loop_carry_written_names(self.tokens, carry, &*self.env);
        let mut names = BTreeSet::new();
        for sc in &self.scopes {
            names.extend(sc.keys().cloned());
        }
        for name in names {
            if !written.contains(&name) {
                continue;
            }
            if let Some(loc) = self.find_local_mut(&name)
                && !loc.is_static_or_global
            {
                loc.definitely_null = false;
                loc.value_fact = ValueFact::Unknown;
                loc.null_assign_span = None;
            }
        }
    }

    /// Guards/facts captured before a loop cannot be trusted after an
    /// iteration that writes one of their locals. Drop guards referencing a
    /// loop-written local and loop-written flow facts at loop entry; guards
    /// and facts re-derived inside the body remain usable.
    pub(super) fn prune_loop_predicate_state(&mut self) {
        let scrub = self.innermost_loop_written_names();
        if scrub.is_empty() {
            return;
        }
        super::loop_edge_scrub_fn::scrub_state(&mut self.scopes, &scrub);
        self.flow_truthy.retain(|fact| {
            !(super::loop_edge_scrub_fn::guard_has_predicate_segment(fact)
                && super::loop_edge_scrub_fn::fact_refs_scrub(fact, &scrub))
        });
    }
}

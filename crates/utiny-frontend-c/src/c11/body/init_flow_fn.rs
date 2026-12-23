use super::preserved_guards_fn::{push_guard, refine_state};
use super::*;

/// Branch-scoped inputs for merging the definite-assignment and guard state
/// after an `if`/`else`. The snapshots are taken while each branch condition
/// is known, so a guard that matches the branch's truthy set promotes a
/// `MaybeInit` local on that path before the paths are merged.
pub(super) struct BranchMerge<'a> {
    pub(super) then_snap: &'a [BTreeMap<String, InitSnapEntry>],
    pub(super) else_snap: &'a [BTreeMap<String, InitSnapEntry>],
    pub(super) then_guards: &'a [BTreeMap<String, Vec<String>>],
    pub(super) else_guards: &'a [BTreeMap<String, Vec<String>>],
    pub(super) then_truthy: &'a [String],
    pub(super) else_truthy: &'a [String],
    pub(super) then_flags: &'a BTreeMap<String, FlagState>,
    pub(super) else_flags: &'a BTreeMap<String, FlagState>,
    pub(super) then_writes: &'a BTreeSet<String>,
    pub(super) else_writes: &'a BTreeSet<String>,
    pub(super) then_term: bool,
    pub(super) else_term: bool,
    pub(super) branch_span: &'a Range<usize>,
    pub(super) cond_guards: (Option<&'a str>, Option<&'a str>),
}

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn clear_guard_refs(&mut self, name: &str) {
        for sc in &mut self.scopes {
            for loc in sc.values_mut() {
                loc.init_guard.retain(|g| !guard_mentions(g, name));
            }
        }
    }

    pub(super) fn snapshot_writes(&self) -> Vec<BTreeMap<String, usize>> {
        self.scopes
            .iter()
            .map(|sc| sc.iter().map(|(k, v)| (k.clone(), v.write_count)).collect())
            .collect()
    }

    pub(super) fn changed_writes(&self, before: &[BTreeMap<String, usize>]) -> BTreeSet<String> {
        let mut changed = BTreeSet::new();
        for (idx, sc) in self.scopes.iter().enumerate() {
            let Some(saved) = before.get(idx) else {
                continue;
            };
            for (k, loc) in sc {
                if saved.get(k).is_some_and(|&n| n != loc.write_count) {
                    changed.insert(k.clone());
                }
            }
        }
        changed
    }

    pub(super) fn escaped_names(&self) -> GuardEscapes {
        self.guard_escapes.clone()
    }

    pub(super) fn snapshot_inits(&self) -> Vec<BTreeMap<String, InitSnapEntry>> {
        self.scopes
            .iter()
            .map(|sc| {
                sc.iter()
                    .map(|(k, v)| (k.clone(), (v.init, v.definitely_null, v.value_fact)))
                    .collect()
            })
            .collect()
    }

    pub(super) fn restore_inits(&mut self, snap: &[BTreeMap<String, InitSnapEntry>]) {
        for (sc, saved) in self.scopes.iter_mut().zip(snap.iter()) {
            for (k, (init, dnull, fact)) in saved {
                if let Some(loc) = sc.get_mut(k) {
                    loc.init = *init;
                    loc.definitely_null = *dnull;
                    loc.value_fact = *fact;
                }
            }
        }
    }

    pub(super) fn snapshot_guards(&self) -> Vec<BTreeMap<String, Vec<String>>> {
        self.scopes
            .iter()
            .map(|sc| {
                sc.iter()
                    .map(|(k, v)| (k.clone(), v.init_guard.clone()))
                    .collect()
            })
            .collect()
    }

    pub(super) fn restore_guards(&mut self, snap: &[BTreeMap<String, Vec<String>>]) {
        for (sc, saved) in self.scopes.iter_mut().zip(snap.iter()) {
            for (k, guard) in saved {
                if let Some(loc) = sc.get_mut(k) {
                    loc.init_guard = guard.clone();
                }
            }
        }
    }

    pub(super) fn merge_branch_inits(&mut self, b: &BranchMerge<'_>) {
        let escaped = self.escaped_names();
        let flow_usable = self.flow_usable_local_names(&escaped);
        let then_blocked = escaped.with_writes(b.then_writes);
        let else_blocked = escaped.with_writes(b.else_writes);
        for (idx, sc) in self.scopes.iter_mut().enumerate() {
            let Some(ts) = b.then_snap.get(idx) else {
                continue;
            };
            let Some(es) = b.else_snap.get(idx) else {
                continue;
            };
            let cand_states: Vec<(String, Option<bool>, Option<bool>)> = sc
                .keys()
                .map(|cand| {
                    (
                        cand.clone(),
                        ts.get(cand).map(|&(_, dnull, _)| dnull),
                        es.get(cand).map(|&(_, dnull, _)| dnull),
                    )
                })
                .collect();
            for (k, loc) in sc.iter_mut() {
                let (raw_ti, tn, tv) =
                    ts.get(k)
                        .copied()
                        .unwrap_or((loc.init, loc.definitely_null, loc.value_fact));
                let (raw_ei, en, ev) =
                    es.get(k)
                        .copied()
                        .unwrap_or((loc.init, loc.definitely_null, loc.value_fact));
                let tg = b.then_guards.get(idx).and_then(|m| m.get(k));
                let eg = b.else_guards.get(idx).and_then(|m| m.get(k));
                let ti = refine_state(raw_ti, tg, b.then_truthy, &then_blocked);
                let ei = refine_state(raw_ei, eg, b.else_truthy, &else_blocked);
                let (init, dnull, fact) = match (b.then_term, b.else_term) {
                    (true, true) => (InitState::Initialized, false, ValueFact::Unknown),
                    (true, false) => (ei, en, ev),
                    (false, true) => (ti, tn, tv),
                    (false, false) => {
                        let init = match (ti, ei) {
                            (InitState::Initialized, InitState::Initialized) => {
                                InitState::Initialized
                            }
                            (InitState::Uninitialized, InitState::Uninitialized) => {
                                InitState::Uninitialized
                            }
                            _ => {
                                loc.uninit_branch_span = Some(b.branch_span.clone());
                                InitState::MaybeInit
                            }
                        };
                        let fact = if init == InitState::Initialized {
                            tv.join(ev)
                        } else {
                            ValueFact::Unknown
                        };
                        (init, tn && en, fact)
                    }
                };
                loc.init = init;
                loc.definitely_null = dnull;
                loc.value_fact = if init == InitState::Initialized {
                    fact
                } else {
                    ValueFact::Unknown
                };
                if loc.init != InitState::MaybeInit {
                    loc.init_guard.clear();
                    continue;
                }
                let mut guards: Vec<String> = Vec::new();
                match (b.then_term, b.else_term) {
                    (false, false) => {
                        if let (Some(a), Some(c)) = (tg, eg) {
                            super::preserved_guards_fn::combine_branch_guards(
                                a,
                                c,
                                &escaped,
                                &mut guards,
                            );
                        }
                        // A true-condition guard stands for "took the then
                        // branch"; only writes to the condition variable in
                        // the uninitialized (else) branch can make that branch
                        // observe the opposite condition later. Symmetrically,
                        // a false-condition guard is only invalidated by then
                        // writes (escaped names still block both).
                        if ti == InitState::Initialized
                            && ei != InitState::Initialized
                            && let Some(g) = b.cond_guards.0
                            && !else_blocked.blocks_guard(g)
                        {
                            push_guard(&mut guards, g);
                        }
                        if ei == InitState::Initialized
                            && ti != InitState::Initialized
                            && let Some(g) = b.cond_guards.1
                            && !then_blocked.blocks_guard(g)
                        {
                            push_guard(&mut guards, g);
                        }
                        if ti == InitState::Initialized && ei != InitState::Initialized {
                            for (cand, td, ed) in &cand_states {
                                if cand != k && *td == Some(false) && *ed == Some(true) {
                                    let tag = format!("$cond:v:{cand}:T");
                                    if !escaped.blocks_guard(&tag) {
                                        push_guard(&mut guards, &tag);
                                    }
                                }
                            }
                        }
                        if ei == InitState::Initialized && ti != InitState::Initialized {
                            for (cand, td, ed) in &cand_states {
                                if cand != k && *td == Some(true) && *ed == Some(false) {
                                    let tag = format!("$cond:v:{cand}:T");
                                    if !escaped.blocks_guard(&tag) {
                                        push_guard(&mut guards, &tag);
                                    }
                                }
                            }
                        }
                        // The initialized arm needs no guard, so guards
                        // that were valid on the still-MaybeInit arm stay
                        // valid after the merge as well (writes on the
                        // initialized arm cannot affect them on the other
                        // arm, and future writes invalidate through
                        // clear_guard_refs).
                        if ti == InitState::Initialized
                            && ei == InitState::MaybeInit
                            && let Some(c) = eg
                        {
                            for g in c {
                                if !escaped.blocks_guard(g) {
                                    push_guard(&mut guards, g);
                                }
                            }
                        }
                        if ei == InitState::Initialized
                            && ti == InitState::MaybeInit
                            && let Some(a) = tg
                        {
                            for g in a {
                                if !escaped.blocks_guard(g) {
                                    push_guard(&mut guards, g);
                                }
                            }
                        }
                        if guards.is_empty() {
                            guards = preserved_uninit_guards(
                                ti,
                                ei,
                                tg,
                                eg,
                                b.then_flags,
                                b.else_flags,
                                &flow_usable,
                            );
                        }
                    }
                    (true, false) => {
                        if let Some(c) = eg {
                            for g in c {
                                if !escaped.blocks_guard(g) {
                                    push_guard(&mut guards, g);
                                }
                            }
                        }
                    }
                    (false, true) => {
                        if let Some(a) = tg {
                            for g in a {
                                if !escaped.blocks_guard(g) {
                                    push_guard(&mut guards, g);
                                }
                            }
                        }
                    }
                    (true, true) => {}
                }
                loc.init_guard = guards;
            }
        }
    }
}

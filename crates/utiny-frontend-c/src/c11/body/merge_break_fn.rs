//! Loop/switch/goto-label init-state merges and label-merge guards,
//! including value-fact and predicate guards (r18 cards 56, 81).

use super::label_merge_guard_fn::{LabelGuardCtx, label_merge_guards};
use super::predicate_guard_fn::{PathFacts, build_scope_meta};
use super::*;

/// Path-aligned facts and guard snapshots supplied by forward-goto label
/// merges (the loop/switch/asm-goto callers pass `None`).
pub(in crate::c11::body) struct LabelMergeCtx<'a> {
    pub(in crate::c11::body) facts: &'a [PathFacts],
    pub(in crate::c11::body) guards: &'a [Vec<BTreeMap<String, Vec<String>>>],
    pub(in crate::c11::body) loop_written: &'a BTreeSet<String>,
}

impl<'a> BodyLowerer<'a, '_, '_> {
    /// W5-P2: merge the init and value-fact states of the paths reaching a
    /// loop exit or a forward-goto label. A variable stays initialized only if
    /// initialized on every merged path, else `MaybeInit`; at label merges a
    /// comparison guard can be derived from scalar value facts on the
    /// uninitialized paths, plus predicate guards from body-summary semantics.
    pub(in crate::c11::body) fn merge_break_inits(
        &mut self,
        snaps: &[InitSnap],
        include_fall_through: bool,
        branch_span: &Range<usize>,
        label_merge: bool,
        zero_flags: &[BTreeSet<String>],
        label_ctx: Option<&LabelMergeCtx<'_>>,
    ) {
        if snaps.is_empty() && include_fall_through {
            return;
        }
        let escaped = label_merge.then(|| self.escaped_names());
        let unstable_guards = self.unstable_guard_locals();
        let have_pred = label_merge && label_ctx.is_some();
        let (scope_meta, innermost) = if have_pred {
            build_scope_meta(&self.scopes)
        } else {
            (Vec::new(), BTreeMap::new())
        };
        let summaries = &self.env.predicate_summaries;
        let pred_uses = &self.predicate_arg_vars;
        let empty_facts = PathFacts::default();
        let mut loop_written: BTreeSet<String> = if have_pred {
            self.scopes
                .iter()
                .flat_map(|sc| sc.keys())
                .filter(|name| self.name_written_in_any_loop(name))
                .cloned()
                .collect()
        } else {
            BTreeSet::new()
        };
        if let Some(ctx) = label_ctx {
            loop_written.extend(ctx.loop_written.iter().cloned());
        }
        for (idx, sc) in self.scopes.iter_mut().enumerate() {
            let mut paths: Vec<BTreeMap<String, InitSnapEntry>> = Vec::new();
            let mut path_snaps: Vec<Option<usize>> = Vec::new();
            let mut path_ctx_idx: Vec<Option<usize>> = Vec::new();
            if include_fall_through {
                paths.push(
                    sc.iter()
                        .map(|(k, v)| (k.clone(), (v.init, v.definitely_null, v.value_fact)))
                        .collect(),
                );
                path_snaps.push(None);
                path_ctx_idx.push(label_ctx.map(|_| 0));
            }
            let offset = usize::from(include_fall_through);
            for (si, snap) in snaps.iter().enumerate() {
                if let Some(sc_snap) = snap.get(idx) {
                    paths.push(sc_snap.clone());
                    path_snaps.push(Some(si));
                    path_ctx_idx.push(label_ctx.map(|_| si + offset));
                }
            }
            if paths.is_empty() {
                continue;
            }
            let names: Vec<String> = sc.keys().cloned().collect();
            let candidates: Vec<String> = if label_merge {
                candidate_names(sc, &names, escaped.as_ref(), &self.addressed)
            } else {
                Vec::new()
            };
            let predicate_ctx = if have_pred {
                let facts_vec: Vec<&PathFacts> = path_ctx_idx
                    .iter()
                    .map(|oi| match (*oi, label_ctx) {
                        (Some(i), Some(c)) => c.facts.get(i).unwrap_or(&empty_facts),
                        _ => &empty_facts,
                    })
                    .collect();
                let guards_vec: Vec<Option<&BTreeMap<String, Vec<String>>>> = path_ctx_idx
                    .iter()
                    .map(|oi| match (*oi, label_ctx) {
                        (Some(i), Some(c)) => c.guards.get(i).and_then(|g| g.get(idx)),
                        _ => None,
                    })
                    .collect();
                Some(LabelGuardCtx {
                    facts: facts_vec,
                    guards: guards_vec,
                    summaries,
                    pred_uses,
                    meta: &scope_meta[idx],
                    innermost: &innermost,
                    loop_written: &loop_written,
                    scope_idx: idx,
                })
            } else {
                None
            };
            for k in &names {
                let loc = sc.get_mut(k).expect("scope key");
                let fallthrough_init = loc.init;
                let old_guard = loc.init_guard.clone();
                let mut states: Vec<InitSnapEntry> = Vec::with_capacity(paths.len());
                for p in &paths {
                    if let Some(&st) = p.get(k) {
                        states.push(st);
                    }
                }
                if states.is_empty() {
                    continue;
                }
                if label_merge
                    && self.addressed.contains(k)
                    && states
                        .iter()
                        .any(|&(s, _, _)| s != InitState::Uninitialized)
                {
                    states.retain(|&(s, _, _)| s != InitState::Uninitialized);
                }
                let all_init = states.iter().all(|&(s, _, _)| s == InitState::Initialized);
                let all_uninit = states
                    .iter()
                    .all(|&(s, _, _)| s == InitState::Uninitialized);
                loc.init = if all_init {
                    InitState::Initialized
                } else if all_uninit {
                    InitState::Uninitialized
                } else {
                    loc.uninit_branch_span = Some(branch_span.clone());
                    InitState::MaybeInit
                };
                loc.definitely_null = states.iter().all(|&(_, dnull, _)| dnull);
                loc.value_fact = if loc.init == InitState::Initialized {
                    merge_path_facts(&states)
                } else {
                    ValueFact::Unknown
                };
                loc.init_guard = if loc.init == InitState::MaybeInit && label_merge {
                    let escaped = escaped.as_ref().expect("label merge escapes");
                    label_merge_guards(
                        &paths,
                        &names,
                        k,
                        &candidates,
                        escaped,
                        predicate_ctx.as_ref(),
                    )
                } else if loc.init == InitState::MaybeInit
                    && include_fall_through
                    && fallthrough_init == InitState::MaybeInit
                    && !old_guard.is_empty()
                {
                    old_guard
                        .into_iter()
                        .filter(|g| {
                            super::guard_snapshot_fn::guard_locals_outside(g, &unstable_guards)
                                && path_snaps.iter().zip(paths.iter()).all(|(si, p)| match si {
                                    None => true,
                                    Some(si) => match p.get(k) {
                                        Some(&(InitState::Initialized, _, _)) => true,
                                        _ => super::guard_snapshot_fn::guard_false_on_snapshot(
                                            g, *si, snaps, zero_flags,
                                        ),
                                    },
                                })
                        })
                        .collect()
                } else {
                    Vec::new()
                };
            }
        }
    }
}

fn candidate_names(
    sc: &BTreeMap<String, Local>,
    names: &[String],
    escaped: Option<&GuardEscapes>,
    addressed: &BTreeSet<String>,
) -> Vec<String> {
    names
        .iter()
        .filter(|name| {
            let Some(loc) = sc.get(*name) else {
                return false;
            };
            !loc.is_static_or_global
                && !loc.quals.is_volatile
                && !loc.quals.is_atomic
                && ValueFact::trackable(&loc.ty)
                && !addressed.contains(*name)
                && !escaped.is_some_and(|e| e.contains_name(name))
        })
        .cloned()
        .collect()
}

fn merge_path_facts(states: &[InitSnapEntry]) -> ValueFact {
    let mut facts = states
        .iter()
        .filter(|&&(s, _, _)| s == InitState::Initialized)
        .map(|&(_, _, f)| f);
    match facts.next() {
        Some(first) => facts.fold(first, |acc, f| acc.join(f)),
        None => ValueFact::Unknown,
    }
}

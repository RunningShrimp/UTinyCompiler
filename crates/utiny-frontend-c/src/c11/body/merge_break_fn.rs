//! Loop/switch/goto-label init-state merges and label-merge guards,
//! including value-fact comparison guards (r18 card 56).

use super::condition_key_fn::comparison_tag_from_base;
use super::predicate_label_fn::{LabelGuardCtx, LabelMergeCtx, predicate_label_guards};
use super::predicate_path_fn::PathFacts;
use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// W5-P2: merge the init and value-fact states of the paths reaching a
    /// loop exit or a forward-goto label. A variable stays initialized only if
    /// initialized on every merged path, else `MaybeInit`; at label merges a
    /// comparison guard can be derived from scalar value facts on the
    /// uninitialized paths.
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
        let have_pred = label_merge && label_ctx.is_some() && self.predicate_paths_enabled;
        let (scope_meta, innermost) = if have_pred {
            super::predicate_path_fn::build_scope_meta(&self.scopes)
        } else {
            (Vec::new(), BTreeMap::new())
        };
        let summaries = &self.env.predicate_summaries;
        let pred_uses = &self.predicate_arg_vars;
        let empty_facts = PathFacts::default();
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
                    let mut guards = label_merge_guards(&paths, &names, k, &candidates, escaped);
                    if let Some(ctx) = predicate_ctx.as_ref() {
                        predicate_label_guards(&paths, k, &candidates, escaped, ctx, &mut guards);
                    }
                    guards
                } else if loc.init == InitState::MaybeInit
                    && include_fall_through
                    && fallthrough_init == InitState::MaybeInit
                    && !old_guard.is_empty()
                {
                    // Loop exit merge: the fall-through path keeps its guard
                    // only when every other path on which `k` is still not
                    // initialized proves that guard false from its snapshot
                    // facts (mm/memblock.c `end_rgn` with `nr_new` zero).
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

fn label_merge_guards(
    paths: &[BTreeMap<String, InitSnapEntry>],
    names: &[String],
    var: &str,
    candidates: &[String],
    escaped: &GuardEscapes,
) -> Vec<String> {
    let mut guards = Vec::new();
    // Preserve the pre-existing definitely-null bare-name guard.
    for cand in names {
        if cand == var {
            continue;
        }
        let mut any_uninit = false;
        let mut guarded = true;
        for p in paths {
            if let Some(&(st, _, _)) = p.get(var)
                && st != InitState::Initialized
            {
                any_uninit = true;
                if !p.get(cand).is_some_and(|&(_, dnull, _)| dnull) {
                    guarded = false;
                    break;
                }
            }
        }
        if any_uninit && guarded {
            push_guard(&mut guards, cand);
            break;
        }
    }
    for cand in candidates {
        if cand == var || escaped.contains_name(cand) {
            continue;
        }
        let mut any_uninit = false;
        let mut facts: Vec<ValueFact> = Vec::new();
        let mut usable = true;
        for p in paths {
            let Some(&(st, _, _)) = p.get(var) else {
                continue;
            };
            if st == InitState::Initialized {
                continue;
            }
            any_uninit = true;
            match p.get(cand) {
                Some(&(cst, _, cf)) if cst == InitState::Initialized && cf.is_known() => {
                    facts.push(cf);
                }
                _ => {
                    usable = false;
                    break;
                }
            }
        }
        if !any_uninit || !usable {
            continue;
        }
        let base = format!("v:{cand}");
        if let Some(v) = facts.first().and_then(|f| f.exact_value())
            && facts.iter().all(|f| f.exact_value() == Some(v))
            && let Some(tag) = comparison_tag_from_base(&base, BinOp::Ne, v)
        {
            push_guard(&mut guards, &tag);
        }
        if facts.iter().all(|f| f.is_zero()) {
            if let Some(tag) = comparison_tag_from_base(&base, BinOp::Ne, 0) {
                push_guard(&mut guards, &tag);
            }
        } else if facts.iter().all(|f| f.is_nonzero()) {
            if let Some(tag) = comparison_tag_from_base(&base, BinOp::Eq, 0) {
                push_guard(&mut guards, &tag);
            }
        }
    }
    guards
}

fn push_guard(guards: &mut Vec<String>, guard: &str) {
    if !guards.iter().any(|g| g == guard) {
        guards.push(guard.to_owned());
    }
}

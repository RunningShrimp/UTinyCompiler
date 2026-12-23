//! Label-merge initialization guards derived from scalar value facts,
//! comparison keys, and (r18-c81) summarized predicate path facts.

use super::condition_key_fn::comparison_tag_from_base;
use super::predicate_eval_fn::{Tri, eval_predicate_on_path};
use super::predicate_guard_fn::{CandidateMeta, PathFacts, negate_guard_fact};
use super::*;
use crate::c11::predicate_summary::PredicateSummary;

pub(in crate::c11::body) struct LabelGuardCtx<'a> {
    pub(in crate::c11::body) facts: Vec<&'a PathFacts>,
    pub(in crate::c11::body) guards: Vec<Option<&'a BTreeMap<String, Vec<String>>>>,
    pub(in crate::c11::body) summaries: &'a BTreeMap<String, PredicateSummary>,
    pub(in crate::c11::body) pred_uses: &'a BTreeMap<String, BTreeSet<String>>,
    pub(in crate::c11::body) meta: &'a BTreeMap<String, CandidateMeta>,
    pub(in crate::c11::body) innermost: &'a BTreeMap<String, usize>,
    pub(in crate::c11::body) loop_written: &'a BTreeSet<String>,
    pub(in crate::c11::body) scope_idx: usize,
}

pub(in crate::c11::body) fn label_merge_guards(
    paths: &[BTreeMap<String, InitSnapEntry>],
    names: &[String],
    var: &str,
    candidates: &[String],
    escaped: &GuardEscapes,
    ctx: Option<&LabelGuardCtx<'_>>,
) -> Vec<String> {
    let mut guards = Vec::new();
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
    if let Some(ctx) = ctx {
        predicate_guards(paths, var, candidates, escaped, ctx, &mut guards);
    }
    guards
}

fn predicate_guards(
    paths: &[BTreeMap<String, InitSnapEntry>],
    var: &str,
    candidates: &[String],
    escaped: &GuardEscapes,
    ctx: &LabelGuardCtx<'_>,
    guards: &mut Vec<String>,
) {
    let mut uninit: Vec<usize> = Vec::new();
    for (pi, p) in paths.iter().enumerate() {
        if let Some(&(st, _, _)) = p.get(var)
            && st != InitState::Initialized
        {
            uninit.push(pi);
        }
    }
    if uninit.is_empty() {
        return;
    }
    for cand in candidates {
        if cand == var || escaped.contains_name(cand) {
            continue;
        }
        let Some(fns) = ctx.pred_uses.get(cand) else {
            continue;
        };
        let Some(meta) = ctx.meta.get(cand) else {
            continue;
        };
        if !meta.pointer
            || ctx.innermost.get(cand) != Some(&ctx.scope_idx)
            || ctx.loop_written.contains(cand)
        {
            continue;
        }
        for fname in fns {
            let Some(summary) = ctx.summaries.get(fname) else {
                continue;
            };
            let mut all_true = true;
            let mut all_false = true;
            let mut usable = true;
            for &pi in &uninit {
                let p = &paths[pi];
                let Some(entry) = p.get(cand) else {
                    usable = false;
                    break;
                };
                if entry.0 != InitState::Initialized {
                    usable = false;
                    break;
                }
                let facts: &[String] = match ctx.facts.get(pi) {
                    Some(pf) if pf.bindings.get(cand).is_some_and(|decl| decl != &meta.decl) => &[],
                    Some(pf) => &pf.facts,
                    None => &[],
                };
                let mut extra: Vec<String> = Vec::new();
                if p.get(var)
                    .is_some_and(|&(st, _, _)| st == InitState::MaybeInit)
                    && let Some(list) = ctx
                        .guards
                        .get(pi)
                        .copied()
                        .flatten()
                        .and_then(|m| m.get(var))
                {
                    for guard in list {
                        if let Some(neg) = negate_guard_fact(guard)
                            && !extra.iter().any(|x| x == &neg)
                        {
                            extra.push(neg);
                        }
                    }
                }
                match eval_predicate_on_path(
                    &summary.formula,
                    cand,
                    Some(entry),
                    facts,
                    &extra,
                    ctx.summaries,
                ) {
                    Tri::True => all_false = false,
                    Tri::False => all_true = false,
                    Tri::Unknown => {
                        all_true = false;
                        all_false = false;
                    }
                }
                if !all_true && !all_false {
                    usable = false;
                    break;
                }
            }
            if !usable || (!all_true && !all_false) {
                continue;
            }
            let tag = if all_true {
                format!("$cond:p:{fname}:v:{cand}:F")
            } else {
                format!("$cond:p:{fname}:v:{cand}:T")
            };
            push_guard(guards, &tag);
        }
    }
}

fn push_guard(guards: &mut Vec<String>, guard: &str) {
    if !guards.iter().any(|g| g == guard) {
        guards.push(guard.to_owned());
    }
}

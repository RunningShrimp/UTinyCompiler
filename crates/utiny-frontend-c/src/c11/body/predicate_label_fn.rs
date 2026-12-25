//! r18-c86: label-merge initialization guards derived from body-summarized
//! unary pointer predicates on loop-free goto/label paths.

use super::predicate_eval_fn::{Tri, eval_predicate_on_path};
use super::predicate_path_fn::{CandidateMeta, PathFacts};
use super::*;
use crate::c11::predicate_summary::PredicateSummary;

/// Path-aligned path facts and guard snapshots supplied by forward-goto
/// label merges in loop-free functions.
pub(in crate::c11::body) struct LabelMergeCtx<'a> {
    pub(in crate::c11::body) facts: &'a [PathFacts],
    pub(in crate::c11::body) guards: &'a [Vec<BTreeMap<String, Vec<String>>>],
}

/// Per-scope evaluation context for predicate guards at one label merge.
pub(in crate::c11::body) struct LabelGuardCtx<'a> {
    pub(in crate::c11::body) facts: Vec<&'a PathFacts>,
    pub(in crate::c11::body) guards: Vec<Option<&'a BTreeMap<String, Vec<String>>>>,
    pub(in crate::c11::body) summaries: &'a BTreeMap<String, PredicateSummary>,
    pub(in crate::c11::body) pred_uses: &'a BTreeMap<String, BTreeSet<String>>,
    pub(in crate::c11::body) meta: &'a BTreeMap<String, CandidateMeta>,
    pub(in crate::c11::body) innermost: &'a BTreeMap<String, usize>,
    pub(in crate::c11::body) scope_idx: usize,
}

pub(in crate::c11::body) fn predicate_label_guards(
    paths: &[BTreeMap<String, InitSnapEntry>],
    var: &str,
    candidates: &[String],
    escaped: &GuardEscapes,
    ctx: &LabelGuardCtx<'_>,
    guards: &mut Vec<String>,
) {
    // Every incoming path must carry the target variable; otherwise the
    // uninitialized-path set cannot be characterized conservatively.
    if paths.is_empty() || paths.iter().any(|p| !p.contains_key(var)) {
        return;
    }
    let mut uninit: Vec<usize> = Vec::new();
    for (pi, p) in paths.iter().enumerate() {
        if p.get(var)
            .is_some_and(|&(st, _, _)| st != InitState::Initialized)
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
        if !meta.pointer || ctx.innermost.get(cand) != Some(&ctx.scope_idx) {
            continue;
        }
        // The condition variable itself must be initialized on every path.
        if paths
            .iter()
            .any(|p| !matches!(p.get(cand), Some(&(InitState::Initialized, _, _))))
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

pub(super) fn negate_guard_fact(guard: &str) -> Option<String> {
    let guard = guard.trim();
    if guard.is_empty() || guard.contains('&') {
        return None;
    }
    if let Some(rest) = guard.strip_prefix("$cond:") {
        if let Some(body) = rest.strip_suffix(":T") {
            return Some(format!("$cond:{body}:F"));
        }
        if let Some(body) = rest.strip_suffix(":F") {
            return Some(format!("$cond:{body}:T"));
        }
        return None;
    }
    if is_ident(guard) {
        return Some(format!("$cond:v:{guard}:F"));
    }
    None
}

fn is_ident(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn push_guard(guards: &mut Vec<String>, guard: &str) {
    if !guards.iter().any(|g| g == guard) {
        guards.push(guard.to_owned());
    }
}

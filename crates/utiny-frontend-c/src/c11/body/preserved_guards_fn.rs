use super::flow_facts_fn::{flow_positive_fact_name, guard_segments};
use super::*;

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

/// Combines the guards from both fall-through arms. A guard valid on both
/// paths is either present verbatim on both, or the conjunction of one guard
/// from each path (e.g. then `insert`, else `insert&nr_new`).
pub(super) fn combine_branch_guards(
    then_guards: &[String],
    else_guards: &[String],
    escaped: &GuardEscapes,
    out: &mut Vec<String>,
) {
    let mut exact = false;
    for g in then_guards {
        if else_guards.contains(g) && !escaped.blocks_guard(g) {
            push_unique(out, g.clone());
            exact = true;
        }
    }
    if exact {
        return;
    }
    for t in then_guards {
        for e in else_guards {
            let mut parts: Vec<&str> = Vec::new();
            for seg in t.split('&').chain(e.split('&')) {
                if !seg.is_empty() && !parts.contains(&seg) {
                    parts.push(seg);
                }
            }
            let combined = parts.join("&");
            if !combined.is_empty() && !escaped.blocks_guard(&combined) {
                push_unique(out, combined);
            }
        }
    }
}

pub(super) fn refine_state(
    state: InitState,
    guards: Option<&Vec<String>>,
    truthy: &[String],
    blocked: &GuardEscapes,
) -> InitState {
    if state == InitState::MaybeInit
        && guards.is_some_and(|gs| {
            gs.iter().any(|g| {
                super::flow_facts_fn::guard_matches_facts(g, |seg| truthy.iter().any(|t| t == seg))
                    && !blocked.blocks_guard(g)
            })
        })
    {
        InitState::Initialized
    } else {
        state
    }
}

pub(super) fn push_guard(guards: &mut Vec<String>, guard: &str) {
    if !guards.iter().any(|g| g == guard) {
        guards.push(guard.to_owned());
    }
}

fn push_unique(out: &mut Vec<String>, guard: String) {
    if !out.iter().any(|existing| existing == &guard) {
        out.push(guard);
    }
}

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

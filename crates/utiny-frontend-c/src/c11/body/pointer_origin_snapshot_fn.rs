//! r18-K1: snapshot, restore and merge pointer origin state across branches.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn snapshot_origin_state(&self) -> OriginSnap {
        self.scopes
            .iter()
            .map(|sc| {
                sc.iter()
                    .map(|(name, loc)| {
                        (
                            name.clone(),
                            OriginState {
                                origins: loc.origins.clone(),
                                conditional_init: loc.conditional_init,
                            },
                        )
                    })
                    .collect()
            })
            .collect()
    }

    pub(super) fn restore_origin_state(&mut self, snap: &OriginSnap) {
        for (sc, saved) in self.scopes.iter_mut().zip(snap.iter()) {
            for (name, state) in saved {
                if let Some(loc) = sc.get_mut(name) {
                    loc.origins = state.origins.clone();
                    loc.conditional_init = state.conditional_init;
                }
            }
        }
    }

    pub(super) fn merge_branch_origin_state(
        &mut self,
        then_snap: &OriginSnap,
        else_snap: &OriginSnap,
        then_inits: &[BTreeMap<String, InitSnapEntry>],
        else_inits: &[BTreeMap<String, InitSnapEntry>],
        then_term: bool,
        else_term: bool,
    ) {
        for (idx, sc) in self.scopes.iter_mut().enumerate() {
            for (name, loc) in sc.iter_mut() {
                let (t_orig, t_cond) = then_snap
                    .get(idx)
                    .and_then(|m| m.get(name))
                    .map_or((Vec::new(), loc.conditional_init), |s| {
                        (s.origins.clone(), s.conditional_init)
                    });
                let (e_orig, e_cond) = else_snap
                    .get(idx)
                    .and_then(|m| m.get(name))
                    .map_or((Vec::new(), loc.conditional_init), |s| {
                        (s.origins.clone(), s.conditional_init)
                    });
                let t_entry = then_inits
                    .get(idx)
                    .and_then(|m| m.get(name))
                    .copied()
                    .unwrap_or((loc.init, loc.definitely_null, loc.value_fact));
                let e_entry = else_inits
                    .get(idx)
                    .and_then(|m| m.get(name))
                    .copied()
                    .unwrap_or((loc.init, loc.definitely_null, loc.value_fact));
                let t_eff = effective_origins(t_orig, t_entry);
                let e_eff = effective_origins(e_orig, e_entry);
                let (origins, conditional_init) = match (then_term, else_term) {
                    (true, true) => (Vec::new(), t_cond || e_cond),
                    (true, false) => (e_eff, e_cond),
                    (false, true) => (t_eff, t_cond),
                    (false, false) => (union_origins(&t_eff, &e_eff), t_cond || e_cond),
                };
                loc.origins = origins;
                loc.conditional_init = conditional_init;
            }
        }
    }

    pub(super) fn clear_local_origins(&mut self, name: &str) {
        if let Some(loc) = self.find_local_mut(name) {
            loc.origins.clear();
        }
    }

    pub(super) fn clear_all_origins(&mut self) {
        for sc in &mut self.scopes {
            for loc in sc.values_mut() {
                loc.origins.clear();
            }
        }
    }
}

/// An initialized pointer with no recorded origin may still hold an unknown
/// non-null value (parameter, declaration initializer, missed surface). Add a
/// blocking unknown origin so a union with a later known assignment can never
/// drop that possible source.
fn effective_origins(origins: Vec<ValueOrigin>, entry: InitSnapEntry) -> Vec<ValueOrigin> {
    let (init, definitely_null, fact) = entry;
    if origins.is_empty() && init == InitState::Initialized && !definitely_null && !fact.is_zero() {
        vec![ValueOrigin::unknown()]
    } else {
        origins
    }
}

fn union_origins(a: &[ValueOrigin], b: &[ValueOrigin]) -> Vec<ValueOrigin> {
    let mut out = Vec::new();
    for origin in a.iter().chain(b.iter()) {
        if !out.contains(origin) {
            out.push(origin.clone());
        }
    }
    out
}

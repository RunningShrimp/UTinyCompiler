//! Restores outer shadowed analysis state when a shadowing scope ends.

use super::shadow_save_fn::ShadowLocalRef;
use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn restore_shadowed_name_state(&mut self, save: &ShadowSave) {
        let escaped = self.escaped_names();
        let name = save.outer.name.as_str();
        if !self.shadow_ref_unchanged(&save.outer, &escaped) {
            return;
        }
        if let Some(state) = &save.flag_state {
            let mut filtered = state.clone();
            if let FlagState::Truthy(list) | FlagState::Implies(list) = &mut filtered {
                list.retain(|(n, decl)| {
                    self.find_local(n)
                        .is_some_and(|loc| loc.declaration == *decl)
                        && !escaped.blocks_guard(n)
                });
            }
            self.flag_implies.insert(name.to_owned(), filtered);
        } else {
            self.flag_implies.remove(name);
        }
        for fact in &save.flow_facts {
            if !escaped.blocks_guard(fact)
                && !self.flow_truthy.iter().any(|f| f == fact)
                && self.flow_fact_allowed(fact)
            {
                self.flow_truthy.push(fact.clone());
            }
        }
        for fact in &save.truthy_facts {
            if !escaped.blocks_guard(fact) && !self.truthy_locals.iter().any(|f| f == fact) {
                self.truthy_locals.push(fact.clone());
            }
        }
        for g in &save.guards {
            if g.cond_unresolved
                || escaped.blocks_guard(&g.guard)
                || !g
                    .cond_locals
                    .iter()
                    .all(|r| self.shadow_ref_unchanged(r, &escaped))
            {
                continue;
            }
            if self.addressed.contains(&g.local_name) || escaped.contains_name(&g.local_name) {
                continue;
            }
            let Some(loc) = self.find_local(&g.local_name) else {
                continue;
            };
            if loc.declaration != g.local_decl
                || loc.write_count != g.local_write_count
                || loc.init != g.local_init
            {
                continue;
            }
            if let Some(loc_mut) = self.find_local_mut(&g.local_name)
                && !loc_mut.init_guard.iter().any(|x| x == &g.guard)
            {
                loc_mut.init_guard.push(g.guard.clone());
            }
        }
        for imp in &save.implied {
            let flag_ok = imp
                .flag_ref
                .as_ref()
                .is_some_and(|r| self.shadow_ref_unchanged(r, &escaped))
                && !escaped.blocks_guard(&imp.flag_name);
            if !flag_ok {
                continue;
            }
            let local_ok = self
                .find_local(name)
                .is_some_and(|loc| loc.declaration == imp.implied.1);
            if !local_ok || self.addressed.contains(name) || escaped.contains_name(name) {
                continue;
            }
            if let Some(state) = self.flag_implies.get_mut(&imp.flag_name) {
                match state {
                    FlagState::Zero => {}
                    FlagState::Truthy(list) | FlagState::Implies(list) => {
                        if !list
                            .iter()
                            .any(|(n, d)| n == &imp.implied.0 && d == &imp.implied.1)
                        {
                            list.push(imp.implied.clone());
                        }
                    }
                }
            }
        }
    }

    pub(super) fn shadow_ref_unchanged(&self, r: &ShadowLocalRef, escaped: &GuardEscapes) -> bool {
        if self.addressed.contains(&r.name) || escaped.contains_name(&r.name) {
            return false;
        }
        let Some(loc) = self.find_local(&r.name) else {
            return false;
        };
        loc.declaration == r.declaration && loc.write_count == r.write_count && loc.init == r.init
    }
}

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Drops every name-indexed analysis fact bound to `name`. Called when a
    /// declaration shadows an enclosing name and when a lexical scope ends,
    /// so inner bindings cannot activate outer guards or leak flag/flow state.
    pub(super) fn clear_shadowed_name_facts(&mut self, name: &str) {
        self.clear_local_origins(name);
        self.invalidate_flow_facts(name);
        self.clear_guard_refs(name);
        self.flag_implies.remove(name);
        for state in self.flag_implies.values_mut() {
            match state {
                FlagState::Zero => {}
                FlagState::Truthy(implied) | FlagState::Implies(implied) => {
                    implied.retain(|(n, _)| n != name);
                }
            }
        }
        self.truthy_locals.retain(|t| !guard_mentions(t, name));
    }

    pub(super) fn clear_popped_scope_facts(&mut self, popped: &BTreeMap<String, Local>) {
        for name in popped.keys() {
            self.clear_shadowed_name_facts(name);
        }
    }
}

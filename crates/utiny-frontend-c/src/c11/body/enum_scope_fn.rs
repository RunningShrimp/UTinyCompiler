//! Resolution order between block-scope locals and enumerators.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Innermost visible local variable binding `(scope layer, decl start)`.
    pub(super) fn local_binding_rank(&self, name: &str) -> Option<(usize, usize)> {
        self.scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(layer, scope)| scope.get(name).map(|loc| (layer, loc.declaration.start)))
    }

    /// True when the visible binding of `name` is a local variable rather
    /// than a block-scope enumerator (C11 ordinary-identifier namespace:
    /// an inner scope or later declaration in the same scope wins).
    pub(super) fn var_resolves_to_local(&self, name: &str) -> bool {
        let Some((local_layer, local_start)) = self.local_binding_rank(name) else {
            return false;
        };
        let Some((enum_layer, enum_start)) = self.env.local_enum_decl_start(name) else {
            return true;
        };
        // local_enum_scopes mirrors local_type_scopes: its bottom file layer
        // (0) sits below the parameter layer (1) mapped to scopes[0].
        let enum_local_layer = enum_layer.saturating_sub(1);
        if local_layer != enum_local_layer {
            return local_layer > enum_local_layer;
        }
        local_start >= enum_start
    }

    /// Visible enumerator `(type, value)` when it wins over any visible
    /// local variable of the same name.
    pub(super) fn enum_const_resolves(&self, name: &str) -> Option<(C11Type, i128)> {
        if self.var_resolves_to_local(name) {
            return None;
        }
        self.env.lookup_enum_const(name)
    }
}

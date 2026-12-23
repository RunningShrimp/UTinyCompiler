use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Enters the lexical scope of a compound statement parsed by hand
    /// (`for` header scope and `switch` body) with the same symbol layers as
    /// `parse_block`: locals, block-scope `extern` functions, mirrored local
    /// types, local typedefs, GNU local labels, struct/union/enum tags, and
    /// the IR scope marker.
    pub(super) fn enter_manual_scope(&mut self) {
        self.label_scopes.push(BTreeMap::new());
        self.push_pushed_scope(self.index);
    }

    /// Leaves a scope entered by `enter_manual_scope` on both normal and
    /// error exits. On the normal path it emits `ScopeExit` and checks the
    /// popped locals for unused diagnostics, mirroring `parse_block`; the
    /// error path only restores every scope stack.
    pub(super) fn leave_manual_scope(&mut self, submit: bool) {
        self.label_scopes.pop();
        self.pop_pushed_scope(submit, submit);
    }
}

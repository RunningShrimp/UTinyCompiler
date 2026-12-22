use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Enters the lexical scope of a compound statement parsed by hand
    /// (`for` header scope and `switch` body) with the same symbol layers as
    /// `parse_block`: locals, block-scope `extern` functions, mirrored local
    /// types, local typedefs, GNU local labels, struct/union/enum tags, and
    /// the IR scope marker.
    pub(super) fn enter_manual_scope(&mut self) {
        self.scopes.push(BTreeMap::new());
        self.label_scopes.push(BTreeMap::new());
        self.block_fn_scopes.push(BTreeMap::new());
        self.env.local_type_scopes.push(BTreeMap::new());
        self.env.local_typedef_scopes.push(BTreeMap::new());
        self.env.push_local_tag_scope();
        self.emit(InstructionV2::ScopeEnter);
    }

    /// Leaves a scope entered by `enter_manual_scope` on both normal and
    /// error exits. On the normal path it emits `ScopeExit` and checks the
    /// popped locals for unused diagnostics, mirroring `parse_block`; the
    /// error path only restores every scope stack.
    pub(super) fn leave_manual_scope(&mut self, submit: bool) {
        if submit {
            self.emit(InstructionV2::ScopeExit);
        }
        self.block_fn_scopes.pop();
        self.env.local_typedef_scopes.pop();
        self.env.pop_local_tag_scope();
        self.label_scopes.pop();
        let popped = self.scopes.pop();
        if let Some(popped) = &popped {
            self.clear_popped_scope_facts(popped);
        }
        self.env.local_type_scopes.pop();
        if submit && let Some(popped) = popped {
            self.check_unused_scope(&popped);
        }
    }
}

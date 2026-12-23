//! Save/restore of outer name-indexed analysis state across a shadowing
//! block-scope declaration. A shadow declaration hides the outer binding for
//! the duration of its scope; facts that depend only on the outer local stay
//! valid when the scope ends unless the outer variable or a guard condition
//! variable was written, addressed, or escaped inside the scope.

use super::*;

#[derive(Clone)]
pub(super) struct ShadowLocalRef {
    pub(super) name: String,
    pub(super) declaration: Range<usize>,
    pub(super) write_count: usize,
    pub(super) init: InitState,
}

#[derive(Clone)]
pub(super) struct ShadowGuardSave {
    pub(super) local_name: String,
    pub(super) local_decl: Range<usize>,
    pub(super) local_write_count: usize,
    pub(super) local_init: InitState,
    pub(super) guard: String,
    pub(super) cond_locals: Vec<ShadowLocalRef>,
    pub(super) cond_unresolved: bool,
}

#[derive(Clone)]
pub(super) struct ShadowImpliedSave {
    pub(super) flag_name: String,
    pub(super) flag_ref: Option<ShadowLocalRef>,
    pub(super) implied: (String, Range<usize>),
}

#[derive(Clone)]
pub(super) struct ShadowSave {
    pub(super) outer: ShadowLocalRef,
    pub(super) flag_state: Option<FlagState>,
    pub(super) flow_facts: Vec<String>,
    pub(super) truthy_facts: Vec<String>,
    pub(super) guards: Vec<ShadowGuardSave>,
    pub(super) implied: Vec<ShadowImpliedSave>,
}

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Innermost visible binding excluding the current scope layer.
    fn outer_local_of(&self, name: &str) -> Option<Local> {
        let len = self.scopes.len();
        if len < 2 {
            return None;
        }
        self.scopes[..len - 1]
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).cloned())
    }

    fn local_ref_for_visible(&self, name: &str) -> Option<ShadowLocalRef> {
        self.find_local(name).map(|loc| ShadowLocalRef {
            name: name.to_owned(),
            declaration: loc.declaration,
            write_count: loc.write_count,
            init: loc.init,
        })
    }

    /// Captures outer name-indexed state before a declaration shadows `name`.
    pub(super) fn note_shadow_declaration(&mut self, name: &str) {
        let Some(outer_loc) = self.outer_local_of(name) else {
            return;
        };
        if self
            .shadow_saves
            .last()
            .is_some_and(|saves| saves.contains_key(name))
        {
            return;
        }
        let outer = ShadowLocalRef {
            name: name.to_owned(),
            declaration: outer_loc.declaration.clone(),
            write_count: outer_loc.write_count,
            init: outer_loc.init,
        };
        let flag_state = self.flag_implies.get(name).cloned();
        let flow_facts = self
            .flow_truthy
            .iter()
            .filter(|f| guard_mentions(f, name))
            .cloned()
            .collect();
        let truthy_facts = self
            .truthy_locals
            .iter()
            .filter(|f| guard_mentions(f, name))
            .cloned()
            .collect();
        let mut guards = Vec::new();
        for sc in &self.scopes {
            for (lname, loc) in sc {
                for guard in &loc.init_guard {
                    if !guard_mentions(guard, name) {
                        continue;
                    }
                    let names = guard_local_names(guard);
                    let cond_locals: Vec<ShadowLocalRef> = names
                        .iter()
                        .filter_map(|cn| self.local_ref_for_visible(cn))
                        .collect();
                    guards.push(ShadowGuardSave {
                        local_name: lname.clone(),
                        local_decl: loc.declaration.clone(),
                        local_write_count: loc.write_count,
                        local_init: loc.init,
                        guard: guard.clone(),
                        cond_unresolved: cond_locals.len() != names.len(),
                        cond_locals,
                    });
                }
            }
        }
        let mut implied = Vec::new();
        for (fname, state) in &self.flag_implies {
            if fname == name {
                continue;
            }
            let list = match state {
                FlagState::Zero => continue,
                FlagState::Truthy(v) | FlagState::Implies(v) => v,
            };
            for entry in list.iter().filter(|(n, _)| n == name) {
                implied.push(ShadowImpliedSave {
                    flag_name: fname.clone(),
                    flag_ref: self.local_ref_for_visible(fname),
                    implied: entry.clone(),
                });
            }
        }
        let save = ShadowSave {
            outer,
            flag_state,
            flow_facts,
            truthy_facts,
            guards,
            implied,
        };
        if let Some(saves) = self.shadow_saves.last_mut() {
            saves.entry(name.to_owned()).or_insert(save);
        }
    }

    /// Pops one pushed lexical scope: clears inner name-indexed state and then
    /// restores any outer state saved when a declaration shadowed its name.
    pub(super) fn pop_shadow_scope_state(&mut self, popped: Option<BTreeMap<String, Local>>) {
        if let Some(popped) = &popped {
            self.clear_popped_scope_facts(popped);
        }
        let saves = self.shadow_saves.pop().unwrap_or_default();
        for name in saves.keys() {
            self.clear_shadowed_name_facts(name);
        }
        for save in saves.values() {
            self.restore_shadowed_name_state(save);
        }
    }

    /// Shared entry for scopes pushed by `parse_block(true)` and
    /// `enter_manual_scope`: pushes every lexical layer, including the shadow
    /// save layer, together so push/pop pairs cannot drift apart.
    pub(super) fn push_pushed_scope(&mut self, token_start: usize) {
        self.pushed_scope_starts.push(token_start);
        self.scopes.push(BTreeMap::new());
        self.shadow_saves.push(BTreeMap::new());
        self.block_fn_scopes.push(BTreeMap::new());
        self.env.local_type_scopes.push(BTreeMap::new());
        self.env.push_local_enum_scope();
        self.env.local_typedef_scopes.push(BTreeMap::new());
        self.env.push_local_tag_scope();
        self.emit(InstructionV2::ScopeEnter);
    }

    /// Shared cleanup for scopes pushed by `parse_block(true)` and
    /// `enter_manual_scope`: pops the local stacks, emits `ScopeExit` when
    /// requested, checks unused locals, and restores outer shadow state.
    pub(super) fn pop_pushed_scope(&mut self, emit_exit: bool, check_unused: bool) {
        let scope_start = self.pushed_scope_starts.pop().unwrap_or(self.index);
        let reuse_safe = !self.scope_has_jump_target(scope_start, self.index);
        if emit_exit {
            self.emit(InstructionV2::ScopeExit);
        }
        self.block_fn_scopes.pop();
        let popped = self.scopes.pop();
        self.env.local_type_scopes.pop();
        self.env.pop_local_enum_scope();
        self.env.local_typedef_scopes.pop();
        self.env.pop_local_tag_scope();
        if check_unused {
            if let Some(popped) = &popped {
                self.check_unused_scope(popped);
            }
        }
        if reuse_safe {
            if let Some(popped) = &popped {
                for loc in popped.values() {
                    self.slot_alloc.release_scope_slot(loc.slot);
                }
            }
        }
        self.pop_shadow_scope_state(popped);
    }

    /// A scope containing a label (goto/asm-goto/computed-goto target) or a
    /// switch `case`/`default` can be jumped into from outside; its local
    /// slots must stay reserved instead of being recycled for later code.
    fn scope_has_jump_target(&self, start: usize, end: usize) -> bool {
        if self
            .label_positions
            .iter()
            .any(|(_, idx)| *idx >= start && *idx < end)
        {
            return true;
        }
        self.tokens.get(start..end).is_some_and(|toks| {
            toks.iter()
                .any(|t| matches!(&t.kind, TokenKind::Keyword(k) if k == "case" || k == "default"))
        })
    }
}

/// Names referenced by a guard token: plain bare identifiers and `v:<name>`
/// segments inside `$cond:` condition keys.
fn guard_local_names(guard: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in guard_segments(guard) {
        if part.is_empty() {
            continue;
        }
        if !part.starts_with('$') && !part.contains(':') {
            if !out.iter().any(|n| n == part) {
                out.push(part.to_owned());
            }
            continue;
        }
        let toks: Vec<&str> = part.split(':').collect();
        for pair in toks.windows(2) {
            if pair[0] == "v" && !pair[1].is_empty() && !out.iter().any(|n| n == pair[1]) {
                out.push(pair[1].to_owned());
            }
        }
    }
    out
}

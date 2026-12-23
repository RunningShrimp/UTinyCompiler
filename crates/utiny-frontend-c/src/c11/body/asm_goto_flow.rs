use super::*;

/// One forward jump edge's init-state snapshot: one scope-layer map each,
/// mirroring `snapshot_inits`' shape.
pub(super) type EdgeInits = InitSnap;

/// All recorded edges of one label, in `asm goto` statement order.
pub(super) type EdgeSnapshots = Vec<EdgeInits>;

/// AG-2 `asm goto` bookkeeping, kept in one default-able struct so the
/// `BodyLowerer` construction sites only gain a single field line.
#[derive(Default)]
pub(super) struct AsmGotoCtx {
    /// First label-table reference per not-yet-defined label name (span of
    /// the identifier); entries are removed when the labeled statement binds
    /// the name, so whatever remains at the end of the function is undefined.
    pub(super) label_refs: BTreeMap<String, Range<usize>>,
    /// Label names already bound by a labeled statement (labels are
    /// function-scoped in C); references to these are backward jumps and are
    /// never reported as undefined.
    pub(super) defined: BTreeSet<String>,
    /// AG-2 commit 2: init-state snapshots per forward jump edge, keyed by
    /// the (still unbound) label name; merged into the sequential state when
    /// the labeled statement binds.
    pub(super) edges: BTreeMap<String, EdgeSnapshots>,
}

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Control-flow side of `asm goto ...;` (AG-2): end the current block in
    /// an `AsmGoto` terminator with one target per label — each bound through
    /// the regular label mechanism (`get_or_create_label`), so forward and
    /// backward references both work — and continue into a fresh fall-through
    /// block. Unlike `goto`, `asm goto` may fall through, so `current` is
    /// never cleared and the statements after the asm stay reachable (compare
    /// `parse_goto_statement`). All steps are safe when an earlier error in
    /// the TU disabled IR emission (`current`/`get_or_create_label` are
    /// `None`): no terminator is emitted and nothing panics.
    pub(super) fn asm_goto_terminate(&mut self, labels: &[(String, Range<usize>)]) {
        for (name, span) in labels {
            if self.const_dead == 0 && (self.current.is_some() || !self.emit_ir) {
                self.reachable_labels.insert(name.clone());
            }
            if self.asm_goto.defined.contains(name) {
                continue;
            }
            self.asm_goto
                .label_refs
                .entry(name.clone())
                .or_insert_with(|| span.clone());
            // AG-2 commit 2: every forward jump edge carries the current init
            // state, exactly like a regular goto's merge (the fall-through
            // path keeps flowing on its own).
            let scrub = self.active_loop_written_names();
            let mut snap = self.snapshot_inits();
            super::loop_edge_scrub_fn::scrub_init_snap(&mut snap, &scrub);
            self.asm_goto
                .edges
                .entry(name.clone())
                .or_default()
                .push(snap);
        }
        let fallthrough = self.new_reachable_block();
        if self.current.is_some() && !labels.is_empty() {
            let mut targets = Vec::with_capacity(labels.len());
            let mut names = Vec::with_capacity(labels.len());
            for (name, _) in labels {
                names.push(name.clone());
                if let Some(block) = self.get_or_create_label(name) {
                    targets.push(block);
                }
            }
            if targets.len() == labels.len() {
                self.end(TerminatorV2::AsmGoto {
                    targets,
                    labels: names,
                });
            }
        }
        self.current = fallthrough;
    }

    /// A labeled statement binds one `asm goto` label target and merges every
    /// recorded forward jump edge's init state into the sequential state
    /// ("all initialized / all uninitialized / else MaybeInit", fall-through
    /// included) — the reads after the label see the merged state.
    /// Backward edges (label already bound) never record snapshots, so no
    /// fixpoint iteration is needed.
    pub(super) fn asm_goto_bind_label(&mut self, name: &str, span: &Range<usize>) {
        self.asm_goto.defined.insert(name.to_owned());
        self.asm_goto.label_refs.remove(name);
        let edges = self.asm_goto.edges.remove(name);
        if let Some(snaps) = edges {
            self.merge_break_inits(&snaps, true, span, true, &[], None);
        }
    }

    /// End-of-function check: every label referenced by an `asm goto` table
    /// must have been bound by a labeled statement in the same function.
    pub(super) fn finish_asm_goto_labels(&mut self) -> C11Result<()> {
        let unresolved: Vec<(String, Range<usize>)> = self
            .asm_goto
            .label_refs
            .iter()
            .map(|(name, span)| (name.clone(), span.clone()))
            .collect();
        for (name, span) in unresolved {
            let err = c11_error(
                self.file,
                span,
                "E-C11-ASM-GOTO-LABEL",
                "type_check",
                format!("`asm goto` label `{name}` is not defined in this function"),
            );
            if !self.in_recovery_mode() {
                return Err(err);
            }
            self.push_diag(err);
        }
        Ok(())
    }
}

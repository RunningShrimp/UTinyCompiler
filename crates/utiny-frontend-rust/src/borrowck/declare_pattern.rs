use super::*;

impl<'a> BorrowCk<'a> {
    pub(super) fn declare_pattern(&mut self, pat: &Pattern) {
        match &pat.kind {
            PatternKind::Binding {
                name,
                mutable,
                subpat,
                ..
            } => {
                if name != "_" {
                    let ty = self
                        .prog
                        .bind_types
                        .get(&span_key_pub(&pat.span))
                        .cloned()
                        .unwrap_or(Ty::Infer);
                    self.declare(name, ty, *mutable, pat.span.clone());
                }
                if let Some(s) = subpat {
                    self.declare_pattern(s);
                }
            }
            PatternKind::Tuple(ps) | PatternKind::Slice(ps) | PatternKind::Or(ps) => {
                for p in ps {
                    self.declare_pattern(p);
                }
            }
            PatternKind::Ref { inner, .. } => self.declare_pattern(inner),
            PatternKind::TupleStruct { fields, .. } => {
                for f in fields {
                    self.declare_pattern(f);
                }
            }
            PatternKind::Struct { fields, .. } => {
                for f in fields {
                    self.declare_pattern(&f.pat);
                }
            }
            _ => {}
        }
    }

    pub(super) fn pattern_binding_ids(&self, pat: &Pattern) -> Vec<usize> {
        let mut out = Vec::new();
        self.collect_binding_ids(pat, &mut out);
        out
    }

    fn collect_binding_ids(&self, pat: &Pattern, out: &mut Vec<usize>) {
        match &pat.kind {
            PatternKind::Binding { name, subpat, .. } => {
                if name != "_" {
                    if let Some(id) = self.lookup(name) {
                        out.push(id);
                    }
                }
                if let Some(s) = subpat {
                    self.collect_binding_ids(s, out);
                }
            }
            PatternKind::Tuple(ps) | PatternKind::Slice(ps) | PatternKind::Or(ps) => {
                for p in ps {
                    self.collect_binding_ids(p, out);
                }
            }
            PatternKind::Ref { inner, .. } => self.collect_binding_ids(inner, out),
            PatternKind::TupleStruct { fields, .. } => {
                for f in fields {
                    self.collect_binding_ids(f, out);
                }
            }
            PatternKind::Struct { fields, .. } => {
                for f in fields {
                    self.collect_binding_ids(&f.pat, out);
                }
            }
            _ => {}
        }
    }

    /// Resolves a place expression to its root local + field path.
    pub(super) fn place_of(&self, expr: &Expr) -> Option<Place> {
        match &expr.kind {
            ExprKind::Path { segments } if segments.len() == 1 => {
                self.lookup(&segments[0].name).map(Place::root_only)
            }
            ExprKind::Field { receiver, field } => {
                let mut p = self.place_of(receiver)?;
                p.path.push(field.clone());
                Some(p)
            }
            ExprKind::TupleIndex { receiver, index } => {
                let mut p = self.place_of(receiver)?;
                p.path.push(index.to_string());
                Some(p)
            }
            ExprKind::Unary {
                op: UnaryOp::Deref,
                expr,
            } => {
                // Deref of a reference: the place is the *target*; conservatively use the
                // reference's loan place.
                if let ExprKind::Path { segments } = &expr.kind {
                    if segments.len() == 1 {
                        if let Some(id) = self.lookup(&segments[0].name) {
                            if let Some(loans) = self.state.loans.get(&id) {
                                if let Some(l) = loans.first() {
                                    return Some(l.place.clone());
                                }
                            }
                        }
                    }
                }
                self.place_of(expr)
            }
            _ => None,
        }
    }

    pub(super) fn origin_of_place(&self, place: &Place) -> RefOrigin {
        if place.root < self.fdef.param_tys.len() {
            RefOrigin::Param(place.root)
        } else {
            RefOrigin::Local(place.root)
        }
    }

    // ------------------------------------------------------------------
    // Move analysis
    // ------------------------------------------------------------------

    pub(super) fn perform_move(&mut self, place: &Place, ty: &Ty, use_span: &SourceSpan) {
        // Using an already-moved place as a move source is itself a use-after-move.
        if self.is_moved(place) {
            self.error_use_after_move(place, ty, use_span);
            return;
        }
        // Borrow check: cannot move while borrowed (live loans overlapping).
        if let Some((loan, holder)) = self.find_conflicting_loan_at(place, false, use_span.start) {
            self.error_borrow_conflict_move(place, &loan, holder, use_span);
            // Move anyway to avoid cascades.
        }
        self.state
            .moved
            .entry(place.root)
            .or_default()
            .push(MovedPart {
                path: place.path.clone(),
                move_span: use_span.clone(),
            });
    }

    fn is_moved(&self, place: &Place) -> bool {
        let Some(parts) = self.state.moved.get(&place.root) else {
            return false;
        };
        // Whole variable moved?
        if parts.iter().any(|p| p.path.is_empty()) {
            return true;
        }
        // The exact path or one of its ancestors moved?
        parts.iter().any(|p| {
            !p.path.is_empty()
                && place.path.len() >= p.path.len()
                && place.path[..p.path.len()] == p.path[..]
        })
    }

    pub(super) fn check_not_moved(&mut self, place: &Place, span: &SourceSpan) {
        if self.is_moved(place) {
            let ty = self
                .locals
                .get(place.root)
                .map(|l| l.ty.clone())
                .unwrap_or(Ty::Infer);
            self.error_use_after_move(place, &ty, span);
        }
    }

    fn error_use_after_move(&mut self, place: &Place, ty: &Ty, use_span: &SourceSpan) {
        let local = &self.locals[place.root];
        let name = place.display(&self.locals);
        let move_span = self
            .state
            .moved
            .get(&place.root)
            .and_then(|parts| {
                parts
                    .iter()
                    .find(|p| {
                        p.path.is_empty()
                            || place.path.starts_with(&p.path)
                            || p.path.starts_with(&place.path)
                    })
                    .or_else(|| parts.first())
            })
            .map(|p| p.move_span.clone())
            .unwrap_or_else(|| local.decl_span.clone());
        let mut d = err_span(
            "E-RUST-USE-AFTER-MOVE",
            "borrow_check",
            format!("borrow of moved value: `{name}`"),
            use_span,
            "borrow the value instead of moving it, or explicitly `.clone()` when an independent copy is needed",
        );
        d.message = format!("value used here after move: `{name}`");
        d.related.push(RelatedSpan::new(
            local.decl_span.file.clone(),
            local.decl_span.start,
            local.decl_span.end,
            format!(
                "move occurs because `{name}` has type `{}`, which does not implement `Copy`",
                ty.resolve_defaults()
                    .strip_lifetimes()
                    .display_in(self.prog)
            ),
        ));
        d.related.push(RelatedSpan::new(
            move_span.file,
            move_span.start,
            move_span.end,
            "value moved here".to_owned(),
        ));
        self.emit(d);
    }

    // ------------------------------------------------------------------
    // Borrow conflict analysis
    // ------------------------------------------------------------------

    /// Finds a live loan overlapping `place`. `shared_ok` = looking for mut-only conflicts.
    /// NLL liveness: a loan is live at byte position `pos` when its holder reference is
    /// read at or after `pos`.
    pub(super) fn find_conflicting_loan_at(
        &self,
        place: &Place,
        shared_ok: bool,
        pos: usize,
    ) -> Option<(Loan, usize)> {
        for (holder, loans) in &self.state.loans {
            for loan in loans {
                if !loan.place.overlaps(place) {
                    continue;
                }
                if shared_ok && !loan.mutable {
                    continue;
                }
                let holder_last_read = self.last_read.get(holder).copied().unwrap_or(0);
                let live_until = loan.last_use.max(holder_last_read);
                if live_until >= pos {
                    return Some((loan.clone(), *holder));
                }
            }
        }
        None
    }

    pub(super) fn conflict_check_new_loan(
        &mut self,
        place: &Place,
        mutable: bool,
        span: &SourceSpan,
    ) {
        if let Some((loan, holder)) = self.find_conflicting_loan_at(place, !mutable, span.start) {
            let _ = holder;
            self.error_borrow_conflict(place, &loan, mutable, span);
        }
    }
}

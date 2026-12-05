use super::*;

impl<'a> BorrowCk<'a> {
    pub(super) fn error_borrow_conflict(
        &mut self,
        place: &Place,
        first: &Loan,
        new_mutable: bool,
        span: &SourceSpan,
    ) {
        let name = place.display(&self.locals);
        let (first_kind, new_kind) = if first.mutable {
            ("mutable", if new_mutable { "mutable" } else { "shared" })
        } else {
            ("shared", "mutable")
        };
        let mut d = err_span(
            "E-RUST-BORROW-CONFLICT",
            "borrow_check",
            format!(
                "cannot borrow `{name}` as {new_kind} because it is also borrowed as {first_kind}"
            ),
            span,
            "finish using the existing borrow before creating a conflicting borrow",
        );
        d.related.push(RelatedSpan::new(
            first.borrow_span.file.clone(),
            first.borrow_span.start,
            first.borrow_span.end,
            format!("first borrow occurs here ({first_kind})"),
        ));
        d.related.push(RelatedSpan::new(
            first.last_use_span.file.clone(),
            first.last_use_span.start,
            first.last_use_span.end,
            "first borrow is later used here".to_owned(),
        ));
        self.emit(d);
    }

    pub(super) fn error_borrow_conflict_move(
        &mut self,
        place: &Place,
        first: &Loan,
        _holder: usize,
        span: &SourceSpan,
    ) {
        let name = place.display(&self.locals);
        let mut d = err_span(
            "E-RUST-BORROW-CONFLICT",
            "borrow_check",
            format!("cannot move out of `{name}` because it is borrowed"),
            span,
            "finish using the borrow before moving the value",
        );
        d.related.push(RelatedSpan::new(
            first.borrow_span.file.clone(),
            first.borrow_span.start,
            first.borrow_span.end,
            "borrow occurs here".to_owned(),
        ));
        d.related.push(RelatedSpan::new(
            first.last_use_span.file.clone(),
            first.last_use_span.start,
            first.last_use_span.end,
            "borrow is later used here".to_owned(),
        ));
        self.emit(d);
    }

    pub(super) fn require_mut_place(&mut self, place: &Place, span: &SourceSpan) {
        self.require_mut_place_impl(place, span, false);
    }

    pub(super) fn require_mut_place_impl(
        &mut self,
        place: &Place,
        span: &SourceSpan,
        through_ref_ok: bool,
    ) {
        let local = &self.locals[place.root];
        // Mutating *through* a `&mut` reference is legal regardless of binding mutability.
        if through_ref_ok && matches!(local.ty, Ty::Ref { mutable: true, .. }) {
            return;
        }
        if !local.mutable && place.path.is_empty() {
            let mut d = err_span(
                "E-RUST-BORROW-MUT-REQUIRED",
                "borrow_check",
                format!(
                    "cannot borrow `{}` as mutable, as it is not declared as mutable",
                    place.display(&self.locals)
                ),
                span,
                format!("declare the binding with `let mut {}`", local.name),
            );
            d.related.push(RelatedSpan::new(
                local.decl_span.file.clone(),
                local.decl_span.start,
                local.decl_span.end,
                format!(
                    "immutable binding `{0}` declared here; consider `let mut {0}`",
                    local.name
                ),
            ));
            self.emit(d);
        }
    }
}

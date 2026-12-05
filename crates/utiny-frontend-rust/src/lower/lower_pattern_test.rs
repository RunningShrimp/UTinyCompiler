use super::*;

impl<'p, 'x> FnLower<'p, 'x> {
    /// Emits a test of `pat` against the value in `scrut_slot`, branching to (matched, failed).
    pub(super) fn lower_pattern_test(
        &mut self,
        pat: &Pattern,
        scrut_slot: usize,
        scrut_ty: &Ty,
        matched: usize,
        failed: usize,
    ) {
        match &pat.kind {
            PatternKind::Wildcard
            | PatternKind::Rest
            | PatternKind::Binding { subpat: None, .. } => {
                self.jump(matched);
            }
            PatternKind::Binding {
                subpat: Some(sub), ..
            } => {
                self.lower_pattern_test(sub, scrut_slot, scrut_ty, matched, failed);
            }
            PatternKind::Ref { inner, .. } => {
                self.lower_pattern_test(inner, scrut_slot, scrut_ty, matched, failed);
            }
            PatternKind::Lit(lit) => {
                self.load_scrut(scrut_slot, scrut_ty);
                self.lower_lit(lit, scrut_ty);
                let id = self.ty_id(scrut_ty);
                self.emit(Inst::CompareAt {
                    ty: id,
                    op: CompareOpV2::Eq,
                    source: pat.span.clone(),
                });
                self.branch(matched, failed);
            }
            PatternKind::Range {
                start,
                end,
                inclusive,
            } => {
                // `x >= lo` then `x <= hi` as nested branches.
                let check_hi = self.new_block();
                if let Some(lo) = start {
                    self.load_scrut(scrut_slot, scrut_ty);
                    self.lower_lit(lo, scrut_ty);
                    let id = self.ty_id(scrut_ty);
                    self.emit(Inst::CompareAt {
                        ty: id,
                        op: CompareOpV2::Ge,
                        source: pat.span.clone(),
                    });
                    self.branch(check_hi, failed);
                } else {
                    self.jump(check_hi);
                }
                self.set_block(check_hi);
                if let Some(hi) = end {
                    self.load_scrut(scrut_slot, scrut_ty);
                    self.lower_lit(hi, scrut_ty);
                    let id = self.ty_id(scrut_ty);
                    self.emit(Inst::CompareAt {
                        ty: id,
                        op: if *inclusive {
                            CompareOpV2::Le
                        } else {
                            CompareOpV2::Lt
                        },
                        source: pat.span.clone(),
                    });
                    self.branch(matched, failed);
                } else {
                    self.jump(matched);
                }
            }
            PatternKind::Or(alts) => {
                let mut alt_fails: Vec<usize> = Vec::new();
                for _ in alts {
                    alt_fails.push(self.new_block());
                }
                for (i, a) in alts.iter().enumerate() {
                    let fail = alt_fails[i];
                    self.lower_pattern_test(a, scrut_slot, scrut_ty, matched, fail);
                    self.set_block(fail);
                }
                self.jump(failed);
            }
            PatternKind::Path(_) | PatternKind::TupleStruct { .. } | PatternKind::Struct { .. } => {
                self.lower_ctor_pattern_test(pat, scrut_slot, scrut_ty, matched, failed);
            }
            PatternKind::Tuple(pats) => {
                self.lower_conjunctive(
                    pats,
                    scrut_slot,
                    scrut_ty,
                    matched,
                    failed,
                    |fl, sub, slot, ty, m, f| {
                        fl.lower_pattern_test(sub, slot, ty, m, f);
                    },
                );
            }
            PatternKind::Slice(_) => {
                self.jump(matched);
            }
        }
    }

    /// Runs a sequence of pattern tests conjunctively over destructure-bound cells.
    fn lower_conjunctive(
        &mut self,
        pats: &[Pattern],
        scrut_slot: usize,
        scrut_ty: &Ty,
        matched: usize,
        failed: usize,
        _recurse: impl Fn(&mut Self, &Pattern, usize, &Ty, usize, usize),
    ) {
        // Tuple pattern: test each element.
        let elem_tys = match scrut_ty {
            Ty::Tuple(ts) => ts.clone(),
            _ => vec![Ty::Infer; pats.len()],
        };
        let mut sub_tests: Vec<usize> = Vec::new();
        for _ in pats {
            sub_tests.push(self.new_block());
        }
        let tuple_ty = self.ty_id(scrut_ty);
        for (i, sp) in pats.iter().enumerate() {
            let ety = elem_tys.get(i).cloned().unwrap_or(Ty::Infer);
            let next = sub_tests[i];
            // Extract element into a temp cell and test.
            let elem_slot = self.new_cell_slot(&ety);
            self.alloc_cell(elem_slot);
            self.load_scrut(scrut_slot, scrut_ty);
            self.emit(Inst::ProjectField {
                ty: tuple_ty,
                field_idx: i,
            });
            self.store_slot(elem_slot);
            self.lower_pattern_test(sp, elem_slot, &ety, next, failed);
            self.set_block(next);
        }
        self.jump(matched);
        let _ = failed;
    }
}

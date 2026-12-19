use super::*;
use crate::c11::CStandardMode;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// GNU dialect gate for case ranges (W4-C): the extension only exists in
    /// `c11-native/0.5`, matching the other GNU-dialect acceptances
    /// (`__int128`, zero-length arrays, statement expressions). ISO profiles
    /// never take the range path, so their `expected symbol :` behavior on
    /// `case X ... Y:` is untouched. The same gate serves the other GNU
    /// acceptances of the body channel (`return <void expression>;`, the
    /// size 1 of a `void`-typed `sizeof` operand).
    pub(in crate::c11::body) fn is_gnu_dialect(&self) -> bool {
        self.env.mode == CStandardMode::C11Native
    }

    /// GNU case range `case LOW ... HIGH:` (W4-C; kernel:
    /// include/linux/printk.h:25 `case '0' ... '7':`). Called after the lower
    /// bound expression was parsed and `...` is the next token; consumes
    /// `... HIGH` (the caller keeps the shared `expect_sym(":")`). Both bounds
    /// must be integer constant expressions (clang 21.1.8, 2026-12-18: a
    /// variable endpoint is "error: expression is not an integer constant
    /// expression", rc=1); returns the upper bound expression, the constant
    /// bounds and the label span.
    pub(super) fn parse_case_range_tail(
        &mut self,
        lo_expr: &Expr,
    ) -> C11Result<(Expr, (i128, i128), Range<usize>)> {
        self.consume_sym("...");
        let hi_expr = self.parse_expr()?;
        let span = lo_expr.span().start..hi_expr.span().end;
        let Some(lo) = lo_expr.const_int_value(self.env) else {
            return Err(c11_error(
                self.file,
                lo_expr.span(),
                "E-C11-SYNTAX",
                "parse",
                "case range lower bound is not an integer constant expression",
            ));
        };
        let Some(hi) = hi_expr.const_int_value(self.env) else {
            return Err(c11_error(
                self.file,
                hi_expr.span(),
                "E-C11-SYNTAX",
                "parse",
                "case range upper bound is not an integer constant expression",
            ));
        };
        if lo > hi {
            // clang parity (21.1.8, 2026-12-18): "warning: empty case range
            // specified", rc=0; the label simply never matches (the emitted
            // `>= LOW` / `<= HIGH` pair is unsatisfiable).
            let mut w = Diagnostic::warning_with_span(
                "W-C11-EMPTY-CASE-RANGE",
                "type_check",
                "empty case range specified",
                self.span(&span),
                "swap the bounds or split the labels into single cases",
            );
            w.anchor = Some(format!("fn:{}/case_range:{}", self.function, span.start));
            self.push_warning(w);
        }
        Ok((hi_expr, (lo, hi), span))
    }

    /// A new range label must not overlap an existing single value or an
    /// existing range (clang 21.1.8, 2026-12-18: range/value overlaps and
    /// overlapping ranges are "error: duplicate case value", rc=1). Empty
    /// ranges (LOW > HIGH) contain no values and conflict with nothing.
    pub(super) fn check_case_range_overlap(
        &self,
        case_values: &BTreeSet<i128>,
        case_ranges: &[(i128, i128)],
        lo: i128,
        hi: i128,
        span: Range<usize>,
    ) -> C11Result<()> {
        if lo > hi {
            return Ok(());
        }
        if let Some(cv) = case_values.iter().find(|cv| lo <= **cv && **cv <= hi) {
            return Err(c11_error(
                self.file,
                span,
                "E-C11-DUP-CASE",
                "type_check",
                format!("duplicate case value {cv} overlaps case range {lo} ... {hi}"),
            ));
        }
        if let Some(&(first, last)) = case_ranges.iter().find(|(a, b)| *a <= hi && lo <= *b) {
            return Err(c11_error(
                self.file,
                span,
                "E-C11-DUP-CASE",
                "type_check",
                format!(
                    "duplicate case value: case range {lo} ... {hi} overlaps case range {first} ... {last}"
                ),
            ));
        }
        Ok(())
    }

    /// A single case value must not repeat an existing single value nor fall
    /// inside an existing range (clang 21.1.8, 2026-12-18: duplicate singles
    /// and singles covered by a range are "error: duplicate case value",
    /// rc=1). GNU dialect only; ISO single-case behavior is unchanged.
    pub(super) fn check_single_case_dup(
        &self,
        case_values: &BTreeSet<i128>,
        case_ranges: &[(i128, i128)],
        cv: i128,
        span: Range<usize>,
    ) -> C11Result<()> {
        let duplicate =
            case_values.contains(&cv) || case_ranges.iter().any(|(a, b)| *a <= cv && cv <= *b);
        if duplicate {
            return Err(c11_error(
                self.file,
                span,
                "E-C11-DUP-CASE",
                "type_check",
                format!("duplicate case value {cv}"),
            ));
        }
        Ok(())
    }

    /// Emits the GNU range dispatch as two comparison blocks between
    /// `test_blk` and the shared `next_test` block: `scrut >= LOW` then
    /// `scrut <= HIGH`; both failing edges join `next_test`, both passing
    /// edges enter `body_blk`. Chosen over per-value expansion so kernel
    /// ranges like `case 0 ... 255:` stay constant-size; the operands reuse
    /// the single-case constant lowering path (`lower_expr_converted`), so
    /// conversion semantics are identical to `case K:`. An empty range
    /// (LOW > HIGH) degenerates to an unsatisfiable test, which is exactly
    /// clang's never-matches behavior for the warning-only case.
    pub(super) fn emit_case_range_test(
        &mut self,
        test_blk: usize,
        next_test: usize,
        body_blk: usize,
        scrut_slot: usize,
        scrut_ty: &C11Type,
        range_info: &(Expr, Expr, (i128, i128), Range<usize>),
    ) -> C11Result<()> {
        let (lo_expr, hi_expr, _, span) = range_info;
        let scrut_ir = self.env.intern_ir(scrut_ty);
        let hi_test = self.new_block();
        self.current = Some(test_blk);
        self.emit(InstructionV2::LoadLocal(scrut_slot));
        self.lower_expr_converted(lo_expr, scrut_ty)?;
        self.emit(InstructionV2::CompareAt {
            ty: scrut_ir,
            op: CompareOpV2::Ge,
            source: self.span(span),
        });
        self.end(TerminatorV2::Branch {
            if_true: hi_test,
            if_false: next_test,
        });
        self.current = Some(hi_test);
        self.emit(InstructionV2::LoadLocal(scrut_slot));
        self.lower_expr_converted(hi_expr, scrut_ty)?;
        self.emit(InstructionV2::CompareAt {
            ty: scrut_ir,
            op: CompareOpV2::Le,
            source: self.span(span),
        });
        self.end(TerminatorV2::Branch {
            if_true: body_blk,
            if_false: next_test,
        });
        Ok(())
    }
}

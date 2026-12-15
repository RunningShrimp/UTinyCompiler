use super::*;

/// A file-scope object declaration without `extern` whose record type was
/// still incomplete when parsed (a tentative definition, C11 6.9.2p2). Its
/// type is the composite type as of the END of the translation unit (C11
/// 6.9.2p3), so `struct Foo x; struct Foo { int a; };` is a complete
/// definition of `x`: the body definition fills the same record slot in
/// place, and the globals lowering runs after the whole file was parsed.
/// `static` tentative definitions are accepted the same way, following the
/// clang default (C11 6.9.2p4 requires them to be complete; clang 21
/// rejects them only with `-pedantic-errors`, measured 2026-12-16). An
/// entry holds the record's env slot plus the declaration span for the
/// end-of-TU diagnostic.
#[derive(Debug, Clone)]
pub(super) struct DeferredIncompleteRecord {
    pub(super) is_union: bool,
    pub(super) record: usize,
    pub(super) span: Range<usize>,
}

impl DeclParser {
    /// Records a tentative definition whose record type is still
    /// incomplete, deferring the storage-size check to end of TU.
    pub(super) fn defer_incomplete_record(
        &mut self,
        is_union: bool,
        record: usize,
        span: Range<usize>,
    ) {
        self.deferred_incomplete.push(DeferredIncompleteRecord {
            is_union,
            record,
            span,
        });
    }

    /// End-of-translation-unit completeness check: every deferred tentative
    /// definition whose record is still incomplete produces the same
    /// `E-TYPE-INCOMPLETE` diagnostic at the recorded declaration span.
    /// Runs when the file's parse loop finishes, before its globals join
    /// the module; the errors are ordinary diagnostics of that file.
    pub(super) fn flush_deferred_incomplete_records(&self, env: &C11TypeEnv) -> Vec<Diagnostic> {
        let mut errs = Vec::new();
        for entry in &self.deferred_incomplete {
            let still_incomplete = if entry.is_union {
                env.unions[entry.record].fields.is_empty()
            } else {
                env.structs[entry.record].fields.is_empty()
            };
            if still_incomplete {
                errs.push(*self.error_at(
                    entry.span.clone(),
                    "E-TYPE-INCOMPLETE",
                    "type_check",
                    "storage size of a record is not yet known (missing struct body)",
                ));
            }
        }
        errs
    }
}

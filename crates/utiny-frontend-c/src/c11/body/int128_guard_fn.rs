use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// K-15 (c11-native/0.5): IR v2 scalar integers cap at 64 bits
    /// (`IntWidth::{I8,I16,I32,I64}`), so a GNU `__int128` / `unsigned
    /// __int128` *computation* cannot be represented once a function body is
    /// materialized into module IR. Semantic checking (T1) accepts the type
    /// everywhere; this gate fires only where the i64/u64 carrier would
    /// silently lose the high half: arithmetic, bitwise, shift, comparison
    /// and unary integer operations with 128-bit operands. Conversions,
    /// initialization, assignment and the union-halves idiom stay
    /// value-exact for carrier-width values and are deliberately not
    /// diagnosed (documented `intern_ir` i64/u64 carrier precedent, same as
    /// `_BitInt`).
    ///
    /// One structured diagnostic per function body (the first offending
    /// operation); never a panic. Mirrors the `E-ABI-VARARGS-UNSUPPORTED`
    /// guard shape (ABI-CC-07). Strict per the K-15b orchestrator ruling
    /// (2026-12-18): `check` materializes function bodies exactly like
    /// `build`, so the gate applies to both with no reachability filter;
    /// only the analyze path (`facts`) skips it.
    pub(super) fn reject_int128_compute(&mut self, ty: &C11Type, span: &Range<usize>) {
        if !self.emit_ir || self.int128_reported {
            return;
        }
        // The analyze path (facts) never lowers bodies; check and build do.
        if self.facts.is_some() {
            return;
        }
        if !matches!(ty, C11Type::Int128 | C11Type::UInt128) {
            return;
        }
        let mut err = c11_error(
            self.file,
            span.clone(),
            "E-ABI-INT128-UNSUPPORTED",
            "link",
            "128-bit integer arithmetic cannot be lowered: IR v2 scalar integers cap at 64 bits",
        );
        err.anchor = Some(format!("fn:{}/int128:{}", self.function, span.start));
        err.help.push(
            "compute in 64-bit halves (e.g. a union of two `unsigned long`) or narrow \
             explicitly with a cast; declarations, initializations, narrowing \
             conversions and union-half copies stay accepted"
                .to_owned(),
        );
        self.int128_reported = true;
        // Always pushed into the bag: once it holds an error the function's
        // IR is not published (`error_count` gate) and `compile_with_cache`
        // fails, so continuing to lower the rest of the body is safe and the
        // diagnostic still surfaces on build/run. No panic path exists.
        self.push_diag(err);
    }
}

//! Function-body constant folding for the bit-count GNU builtins
//! (`c11-native/0.5`, W5-I): `clz`/`ctz`/`ffs`/`popcount`/`parity`/`clrsb`/
//! `abs` with `_l`/`_ll`. The fold reuses the shared
//! `(name -> parameter type -> fold)` table in
//! `parse_const_unary_fn::parse_const_builtins_fn::bitops_const_fn` (W5-F)
//! through the token-level `try_fold_const_bitop_tokens` wrapper, so the
//! body channel and the top-level constant parser can never drift apart.
//! A constant argument collapses the call to an `int` literal (the
//! builtin's result type) in every body context — case labels, block-scope
//! array sizes, static initializers (the synthetic init function lowers
//! through this same parser). A non-constant argument rewinds the index and
//! falls back to the ordinary path, which keeps the pre-existing
//! undeclared-function diagnostic there (the runtime-builtin branch is
//! K-11's scope).

use super::*;
use crate::c11::parse_const_unary_fn::try_fold_const_bitop_tokens;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Tries to fold a bit-count builtin call at the current identifier.
    /// `Ok(None)` keeps the caller on the ordinary expression path so a
    /// non-constant argument (or a foreign name) lands exactly where it
    /// did before this card.
    pub(super) fn parse_bitops_const_body(&mut self, name: &str) -> C11Result<Option<Expr>> {
        let span = self.current_span();
        let entry = self.index;
        let value = match try_fold_const_bitop_tokens(
            name,
            self.tokens,
            &mut self.index,
            self.file,
            self.source_len,
            self.env,
        ) {
            Some(Ok(value)) => value,
            // Non-bitop name or an unfoldable operand: rewind and let the
            // ordinary path lower the call (K-11 runtime branch owns it).
            _ => {
                self.index = entry;
                return Ok(None);
            }
        };
        let end = self.tokens[self.index.saturating_sub(1)].span.end;
        // Every fold result is a non-negative int-domain value
        // (ConstVal::new(out, 32, false)), so the bit-pattern cast below is
        // exact; `as` keeps it panic-free regardless.
        Ok(Some(Expr::IntLit(
            C11Type::Int,
            value.bits as u64,
            span.start..end,
        )))
    }
}

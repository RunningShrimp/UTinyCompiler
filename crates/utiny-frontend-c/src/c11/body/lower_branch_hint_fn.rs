//! GNU branch-hint builtins (`__builtin_expect`, `__builtin_unreachable`),
//! split out of `lower_call.rs` to keep that dispatcher within budget.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// `__builtin_expect(a, b)` folds to `a` — `b` is a pure compile-time
    /// branch-prediction hint and is never evaluated — and
    /// `__builtin_unreachable()` produces no value and no code.
    pub(super) fn lower_branch_hint_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        if name == "__builtin_expect" {
            let Some(first) = args.first() else {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-C11-CALL-TYPE",
                    "type_check",
                    "__builtin_expect requires an operand",
                ));
            };
            return self.lower_expr(first);
        }
        Ok(C11Type::Int)
    }
}

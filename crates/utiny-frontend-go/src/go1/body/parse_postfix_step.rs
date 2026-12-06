use super::*;

mod index;
mod poisoned;
mod selector;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[inline(never)]
    pub(super) fn parse_postfix_step(&mut self, expr: Expr) -> Go1Result<Expr> {
        if expr.is_poisoned() {
            return self.parse_postfix_poisoned(expr);
        }
        if self.cursor.consume(".") {
            self.parse_selector_suffix(expr)
        } else if self.cursor.consume("(") {
            self.parse_indirect_call(expr)
        } else if self.cursor.consume("[") {
            self.parse_index_suffix(expr)
        } else {
            Ok(expr)
        }
    }
}

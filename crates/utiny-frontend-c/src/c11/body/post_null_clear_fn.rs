//! A `for` post expression runs after each iteration; a pointer assigned
//! non-null there must not keep its null-initializer marker while the loop
//! body is lowered (the checker cannot model first-iteration guards like
//! `if (node == *head) return;` before a `prev->next` store).

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn clear_post_null_markers(&mut self, expr: &Expr) {
        if self.const_dead > 0 {
            return;
        }
        match expr {
            Expr::Comma(l, r, _) => {
                self.clear_post_null_markers(l);
                self.clear_post_null_markers(r);
            }
            Expr::Assign(lhs, _, rhs, _) => {
                self.clear_post_null_markers(rhs);
                if let Expr::Var(name, _) = lhs.as_ref()
                    && !self.is_null_ptr_const(rhs)
                    && let Some(loc) = self.find_local_mut(name)
                {
                    loc.null_assign_span = None;
                }
            }
            _ => {}
        }
    }
}

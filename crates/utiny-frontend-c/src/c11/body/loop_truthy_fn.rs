//! r18-U1: scope condition-truthy facts across loop body/post lowering so
//! assignments made in the loop condition RHS (`pos && (n = ..., 1)`) are
//! known initialized inside the body and post expression.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn push_loop_cond_truthy(&mut self, cond: Option<&Expr>, when_true: bool) -> usize {
        let saved = self.truthy_locals.len();
        if let Some(cond) = cond {
            let mut facts = Vec::new();
            self.collect_truthy_when(cond, when_true, &mut facts);
            self.truthy_locals.extend(facts);
        }
        saved
    }
}

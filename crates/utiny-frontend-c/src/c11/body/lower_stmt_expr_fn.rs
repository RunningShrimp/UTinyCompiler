use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// GNU statement expression: lower the captured `{ ... }` block in
    /// place (statements and locals emit into the current block stream),
    /// then yield the value the final expression statement left on the
    /// IR stack (see `parse_expression_statement`).
    pub(super) fn lower_stmt_expr(
        &mut self,
        body: &Range<usize>,
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let saved_index = self.index;
        let saved_depth = self.stmt_expr_depth;
        let saved_result = self.stmt_expr_result_ty.clone();
        self.index = body.start;
        self.stmt_expr_depth = 0;
        self.stmt_expr_result_ty = None;
        let outcome = self.parse_block(true);
        self.index = saved_index;
        self.stmt_expr_depth = saved_depth;
        let result = self.stmt_expr_result_ty.take();
        self.stmt_expr_result_ty = saved_result;
        outcome?;
        let _ = span;
        Ok(result.unwrap_or(C11Type::Void))
    }
}

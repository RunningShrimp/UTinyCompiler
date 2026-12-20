use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// `__alignof__(expr)` / `_Alignof(expr)`: alignment of the static type.
    pub(super) fn eval_alignof_expr(&mut self, expr: &Expr, span: &Range<usize>) -> C11Result<u64> {
        let ty = self.sizeof_operand_ty(expr, span)?;
        if matches!(ty.strip_aligned(), C11Type::Void) && self.is_gnu_dialect() {
            return Ok(1);
        }
        let Some((_, al)) = self.env.size_and_align(&ty) else {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-TYPE-INCOMPLETE",
                "type_check",
                "cannot apply _Alignof to incomplete type",
            ));
        };
        Ok(al)
    }
}

//! r19-c1j2: shared constant-index bounds check for array-valued subscripts.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// C11 6.5.2.1: a constant subscript of an array value must lie in
    /// `[0, len)`. A file-scope `extern T name[]` carries a length-1
    /// placeholder in the C11 type environment, so its check is skipped; the
    /// deadline (`const_dead`) suppresses the check in an unselected branch.
    /// Shared by the value path (`lower_index_expr`) and the address-of path
    /// on an array value base.
    pub(super) fn check_array_subscript_bounds(
        &mut self,
        base: &Expr,
        idx_expr: &Expr,
        len: u64,
    ) -> C11Result<()> {
        let unsized_extern = match base {
            Expr::Var(aname, _) => self.binding_is_file_scope_unsized_extern(aname),
            _ => false,
        };
        if unsized_extern || self.const_dead != 0 {
            return Ok(());
        }
        let Some(cidx) = idx_expr.const_int_value(self.env) else {
            return Ok(());
        };
        if cidx >= 0 && (cidx as u128) < u128::from(len) {
            return Ok(());
        }
        let mut err = c11_error(
            self.file,
            idx_expr.span(),
            "E-CHECK-ARRAY-BOUNDS",
            "type_check",
            format!("constant index {cidx} out of bounds for array length {len}"),
        );
        if let Expr::Var(aname, _) = base {
            if let Some(aloc) = self.find_local(aname) {
                err.related.push(
                    RelatedSpan::new(
                        self.file,
                        aloc.declaration.start,
                        aloc.declaration.end,
                        format!("array `{aname}` of length {len} declared here"),
                    )
                    .with_kind("declaration"),
                );
            }
        }
        Err(err)
    }
}

//! Lvalue struct/union `"m"` asm input lowering (r19-c1g).

use super::*;
use utiny_ir::v2::types::TypeId;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// A struct/union lvalue `m` input denotes the original object's storage
    /// (`lower_addr_of`), matching clang/GCC; non-lvalue aggregates keep the
    /// copy path and never reach here. An incomplete record has no storage to
    /// address and is rejected like the value path.
    pub(super) fn lower_aggregate_memory_input(
        &mut self,
        expr: &Expr,
    ) -> C11Result<(TypeId, C11Type)> {
        let ty = self.expr_static_ty(expr);
        let incomplete = match ty.as_ref().map(|t| t.strip_aligned()) {
            Some(C11Type::Struct(id)) => !self.env.structs[*id].complete,
            Some(C11Type::Union(id)) => !self.env.unions[*id].complete,
            _ => false,
        };
        if incomplete {
            return Err(c11_error(
                self.file,
                expr.span(),
                "E-TYPE-INCOMPLETE",
                "type_check",
                "cannot use an incomplete record as an asm memory operand",
            ));
        }
        let ptr_ty = self.lower_addr_of(expr, &expr.span())?;
        let C11Type::Pointer { ref target, .. } = ptr_ty else {
            return Err(
                self.asm_operand_error(expr, "asm aggregate memory operand must be addressable")
            );
        };
        if !matches!(
            target.strip_aligned(),
            C11Type::Struct(..) | C11Type::Union(..)
        ) {
            return Err(self.asm_operand_error(
                expr,
                "asm aggregate memory operand must address a struct or union",
            ));
        }
        let ty = self.env.intern_ir(target);
        Ok((ty, ptr_ty))
    }
}

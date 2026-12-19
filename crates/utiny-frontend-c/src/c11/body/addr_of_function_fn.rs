//! W9-B (C11 6.3.2.1p4): `&func` — the operand of unary `&` is one of the
//! two contexts where a function designator does NOT decay, but `&f` still
//! yields the function's address with type "pointer to function returning
//! T", the same value the decayed designator `f` has in a value context.
//! The address-of lowering previously consulted only locals, so `&f` failed
//! with `E-C11-DECLARATION: unknown local f` while `f` as a call target or
//! pointer initializer already resolved (see `lower_expr/access.rs`).

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Resolves `name` as a file-scope function symbol (TU definition or
    /// extern thunk) and emits its address (`ConstFunc`, `C11Type::FuncPtr`).
    /// Returns `Ok(None)` when `name` is not a function, leaving the
    /// caller's existing error paths untouched. Callers must consult locals
    /// first: a local declaration shadows a file-scope function.
    pub(super) fn try_lower_function_value(&mut self, name: &str) -> C11Result<Option<C11Type>> {
        let Some(sig) = self.visible.get(name) else {
            return Ok(None);
        };
        let Some(&fidx) = self
            .symbols
            .indices
            .get(name)
            .or_else(|| self.symbols.extern_thunks.and_then(|t| t.get(name)))
        else {
            return Ok(None);
        };
        let fptr = C11Type::FuncPtr {
            params: sig.params.clone(),
            return_type: Box::new(sig.return_type.clone()),
            is_variadic: sig.is_variadic,
        };
        let ir_ty = self.env.intern_ir(&fptr);
        self.emit(InstructionV2::ConstFunc {
            ty: ir_ty,
            function: fidx,
        });
        Ok(Some(fptr))
    }
}

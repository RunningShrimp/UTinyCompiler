//! r19-c1k: static null-pointer diagnostics for GNU asm memory operands.
//!
//! A memory operand (`"m"` input or `=m`/`+m` output) addresses its lvalue
//! object through `lower_addr_of`, which takes the address of a dereference
//! chain without loading through it, so the value path's null check never
//! runs. Walk the operand's lvalue spine and check every pointer dereference
//! before the operand emits any IR (a failed `lower_addr_of` may already have
//! emitted some).

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Checks one asm operand's lvalue spine when `constraint` selects a
    /// memory operand: `=m`/`+m` outputs and exact-`m` inputs. Called before
    /// `lower_addr_of` and input lowering so a null pointer fails before any
    /// IR for this operand is emitted.
    pub(super) fn check_asm_memory_operand_null(
        &mut self,
        expr: &Expr,
        constraint: &str,
        is_output: bool,
    ) -> C11Result<()> {
        let memory = if is_output {
            matches!(constraint.trim(), "m" | "=m" | "+m")
        } else {
            constraint == "m"
        };
        if !memory {
            return Ok(());
        }
        let expr = self.resolve_asm_spine_generic(expr)?;
        self.check_asm_spine_null(&expr)
    }

    /// `_Generic` selects its chosen association's expression, including its
    /// lvalue-ness, so resolve it before inspecting the spine.
    fn resolve_asm_spine_generic(&mut self, expr: &Expr) -> C11Result<Expr> {
        if let Expr::Generic { ctrl, assocs, span } = expr {
            let chosen = self.select_generic_expr(ctrl, assocs, span)?;
            return self.resolve_asm_spine_generic(&chosen);
        }
        Ok(expr.clone())
    }

    /// Walks the lvalue spine (`Deref`, `Arrow`, `Index`, `Field`): checks
    /// each pointer dereference with the value path's null check and never
    /// enters non-lvalue subexpressions such as a subscript index, which the
    /// value path checks itself.
    fn check_asm_spine_null(&mut self, expr: &Expr) -> C11Result<()> {
        match expr {
            Expr::Deref(inner, span) => {
                let inner = self.resolve_asm_spine_generic(inner)?;
                self.check_null_pointer_deref(&inner, span)?;
                self.check_asm_spine_null(&inner)
            }
            Expr::Arrow(base, _, span) => {
                let base = self.resolve_asm_spine_generic(base)?;
                self.check_null_pointer_deref(&base, span)?;
                self.check_asm_spine_null(&base)
            }
            Expr::Index(base, _, span) => {
                let base = self.resolve_asm_spine_generic(base)?;
                let pointer_base = self
                    .expr_static_ty(&base)
                    .is_some_and(|t| matches!(t.strip_aligned(), C11Type::Pointer { .. }));
                if pointer_base {
                    self.check_null_pointer_deref(&base, span)?;
                }
                self.check_asm_spine_null(&base)
            }
            Expr::Field(base, _, _) => {
                let base = self.resolve_asm_spine_generic(base)?;
                self.check_asm_spine_null(&base)
            }
            _ => Ok(()),
        }
    }
}

//! W12-A (ABI-CC-07, user ruling 2026-12-19): the variadic tail of a call.
//! The fixed parameters of a variadic call pop by signature like those of
//! any call; the `tail` operands on top of them are the default-argument-
//! promoted arguments, so each must be a scalar or a pointer. An aggregate
//! has no defined variadic ABI here — the C frontend reports it before
//! lowering and this is the second gate.

use utiny_core::diagnostic::DiagnosticResult;

use super::helpers::*;
use crate::v2::types::*;

/// Pops `tail` operands, the last one first; each must be a scalar or a
/// pointer.
pub(super) fn pop_variadic_tail(
    stack: &mut Vec<TypeId>,
    tail: u32,
    table: &TypeTable,
) -> DiagnosticResult<()> {
    for position in (0..tail as usize).rev() {
        let ty = stack.pop().ok_or_else(stack_err)?;
        match table.get(table.unwrap_named(ty)) {
            Some(
                TypeKind::Int { .. }
                | TypeKind::Bool
                | TypeKind::Float { .. }
                | TypeKind::Complex { .. }
                | TypeKind::Enum { .. }
                | TypeKind::Pointer { .. }
                | TypeKind::Func { .. },
            ) => {}
            _ => {
                return Err(invalid(
                    "E-IR-TYPE",
                    &format!(
                        "variadic tail operand {position} is not a scalar or a pointer: only \
                         promoted scalar arguments may follow the fixed parameters of a variadic call"
                    ),
                ));
            }
        }
    }
    Ok(())
}

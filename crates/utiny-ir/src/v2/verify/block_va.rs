//! W13-A (VA-1 D, ABI-CC-07): the va_list builtins of variadic definitions.
//!
//! `VaStart`, `VaEnd` and `VaCopy` pop pointers to the va_list storage and
//! push nothing; `VaArg` pops one such pointer and pushes a scalar or pointer
//! value of its result type. `MarkVariadic` has no stack effect. The storage
//! pointer needs a pointer type; the aggregate result of `VaArg` is refused
//! here as the second gate behind the C frontend.

use utiny_core::diagnostic::DiagnosticResult;

use super::helpers::*;
use crate::v2::inst::*;
use crate::v2::types::*;

pub(super) fn verify_va(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
    func: &FunctionIrV2,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::MarkVariadic => {}
        InstructionV2::VaStart {
            ptr_ty,
            last_param,
            source,
        } => {
            check_span(source)?;
            if (*last_param as usize) >= func.params.len() {
                return Err(invalid(
                    "E-IR-SHAPE",
                    "VaStart last_param is out of bounds for the function signature",
                ));
            }
            require_pointer(table, *ptr_ty, "VaStart")?;
            pop_expect(stack, *ptr_ty)?;
        }
        InstructionV2::VaEnd { ptr_ty, source } => {
            check_span(source)?;
            require_pointer(table, *ptr_ty, "VaEnd")?;
            pop_expect(stack, *ptr_ty)?;
        }
        InstructionV2::VaCopy { ptr_ty, source } => {
            check_span(source)?;
            require_pointer(table, *ptr_ty, "VaCopy")?;
            pop_expect(stack, *ptr_ty)?;
            pop_expect(stack, *ptr_ty)?;
        }
        InstructionV2::VaArg { ptr_ty, ty, source } => {
            check_span(source)?;
            require_pointer(table, *ptr_ty, "VaArg")?;
            pop_expect(stack, *ptr_ty)?;
            if !va_arg_value_type(table, *ty) {
                return Err(invalid(
                    "E-IR-TYPE",
                    "VaArg result type must be a scalar or a pointer; an aggregate has no variadic ABI",
                ));
            }
            stack.push(*ty);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn require_pointer(table: &TypeTable, ty: TypeId, what: &str) -> DiagnosticResult<()> {
    match table.get(table.unwrap_named(ty)) {
        Some(TypeKind::Pointer { .. }) => Ok(()),
        _ => Err(invalid(
            "E-IR-TYPE",
            &format!("{what} requires a pointer TypeId for its va_list storage operand"),
        )),
    }
}

/// The value types `VaArg` may produce: exactly the promoted scalar and
/// pointer classes a variadic tail operand may carry.
fn va_arg_value_type(table: &TypeTable, ty: TypeId) -> bool {
    matches!(
        table.get(table.unwrap_named(ty)),
        Some(
            TypeKind::Int { .. }
                | TypeKind::Bool
                | TypeKind::Float { .. }
                | TypeKind::Complex { .. }
                | TypeKind::Enum { .. }
                | TypeKind::Pointer { .. }
                | TypeKind::Func { .. }
        )
    )
}

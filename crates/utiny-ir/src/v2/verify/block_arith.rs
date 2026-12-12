use utiny_core::diagnostic::DiagnosticResult;

use super::helpers::*;
use crate::v2::inst::*;
use crate::v2::types::*;

pub(super) fn verify_arithmetic_ops(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::ComplexOpAt { ty, op, source } => {
            check_span(source)?;
            let TypeKind::Complex { elem } = *require_type(table, *ty)? else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "ComplexOpAt requires a complex TypeId",
                ));
            };
            let elem_ty = table.float_id(elem);
            match op {
                ComplexOp::Add | ComplexOp::Sub | ComplexOp::Mul | ComplexOp::Div => {
                    pop_expect(stack, *ty)?;
                    pop_expect(stack, *ty)?;
                    stack.push(*ty);
                }
                ComplexOp::Neg => {
                    pop_expect(stack, *ty)?;
                    stack.push(*ty);
                }
                ComplexOp::Real | ComplexOp::Imag => {
                    pop_expect(stack, *ty)?;
                    stack.push(elem_ty);
                }
                ComplexOp::Make => {
                    pop_expect(stack, elem_ty)?;
                    pop_expect(stack, elem_ty)?;
                    stack.push(*ty);
                }
            }
        }
        InstructionV2::CompareAt { ty, op, source } => {
            check_span(source)?;
            let kind = require_type(table, table.unwrap_named(*ty))?;
            let ordering_ok = matches!(
                kind,
                TypeKind::Int { .. }
                    | TypeKind::Float { .. }
                    | TypeKind::String
                    | TypeKind::Pointer {
                        allow_arithmetic: true,
                        ..
                    }
            );
            let eq_only_ok = table.is_comparable(*ty)
                || matches!(
                    kind,
                    TypeKind::Slice { .. } | TypeKind::Func { .. } | TypeKind::Map { .. }
                );
            if !ordering_ok && !(eq_only_ok && matches!(op, CompareOpV2::Eq | CompareOpV2::Ne)) {
                if matches!(
                    kind,
                    TypeKind::Pointer {
                        allow_arithmetic: false,
                        ..
                    }
                ) {
                    return Err(invalid(
                        "E-IR-PTR-ARITH",
                        "ordering comparison is disallowed on non-arithmetic pointers",
                    ));
                }
                return Err(invalid(
                    "E-IR-TYPE",
                    "CompareAt operator is not valid for operand type",
                ));
            }
            pop_expect(stack, *ty)?;
            pop_expect(stack, *ty)?;
            stack.push(table.bool_id());
        }
        InstructionV2::Not => {
            pop_expect(stack, table.bool_id())?;
            stack.push(table.bool_id());
        }
        InstructionV2::CastAt {
            from,
            to,
            mode,
            source,
        } => {
            check_span(source)?;
            let from_kind = require_type(table, *from)?;
            let to_kind = require_type(table, *to)?;
            if !cast_is_valid(table, from_kind, to_kind, *mode) {
                return Err(invalid(
                    "E-IR-CAST",
                    &format!(
                        "invalid CastAt source/target type combination for mode {:?} (from {:?}, to {:?})",
                        mode, from_kind, to_kind
                    ),
                ));
            }
            pop_expect(stack, *from)?;
            stack.push(*to);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

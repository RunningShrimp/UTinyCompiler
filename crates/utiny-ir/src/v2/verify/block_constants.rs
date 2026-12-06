use utiny_core::diagnostic::DiagnosticResult;

use super::helpers::*;
use super::types_state::*;
use crate::v2::inst::*;
use crate::v2::types::*;

pub(super) fn verify_constants(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    effects: &mut LocalEffects,
    table: &TypeTable,
    functions: &[FunctionIrV2],
    locals: &[Option<TypeId>],
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::ConstUnit => {}
        InstructionV2::ConstBool(_) => stack.push(table.bool_id()),
        InstructionV2::ConstInt { ty, .. } => {
            if !matches!(require_type(table, *ty)?, TypeKind::Int { .. }) {
                return Err(invalid("E-IR-TYPE", "ConstInt requires an integer TypeId"));
            }
            stack.push(*ty);
        }
        InstructionV2::ConstFloat { ty, .. } => {
            if !matches!(require_type(table, *ty)?, TypeKind::Float { .. }) {
                return Err(invalid("E-IR-TYPE", "ConstFloat requires a float TypeId"));
            }
            stack.push(*ty);
        }
        InstructionV2::ConstComplex { ty, .. } => {
            if !matches!(require_type(table, *ty)?, TypeKind::Complex { .. }) {
                return Err(invalid(
                    "E-IR-TYPE",
                    "ConstComplex requires a complex TypeId",
                ));
            }
            stack.push(*ty);
        }
        InstructionV2::ConstString(_) => {
            stack.push(table.string_id());
        }
        InstructionV2::ConstNull(ty) => {
            match require_type(table, table.unwrap_named(*ty))? {
                TypeKind::Pointer { .. }
                | TypeKind::Slice { .. }
                | TypeKind::Func { .. }
                | TypeKind::Map { .. }
                | TypeKind::Interface { .. }
                | TypeKind::Chan { .. } => {}
                _ => {
                    return Err(invalid(
                        "E-IR-TYPE",
                        "ConstNull requires Pointer, Slice, Func, Map or Interface TypeId",
                    ));
                }
            }
            stack.push(*ty);
        }
        InstructionV2::ConstFunc { ty, function } => {
            let TypeKind::Func {
                params,
                results,
                is_closure,
            } = require_type(table, *ty)?
            else {
                return Err(invalid("E-IR-TYPE", "ConstFunc requires Func TypeId"));
            };
            if *is_closure {
                return Err(invalid(
                    "E-IR-TYPE",
                    "ConstFunc cannot construct a closure-capable Func TypeId; use MakeClosure",
                ));
            }
            let callee = functions
                .get(*function)
                .ok_or_else(|| invalid("E-IR-CALL", "ConstFunc refers to missing function"))?;
            if callee.params != *params || callee.results != *results {
                return Err(invalid(
                    "E-IR-TYPE",
                    "ConstFunc signature does not match target function",
                ));
            }
            stack.push(*ty);
        }
        InstructionV2::ZeroInit(ty) => {
            require_non_unit_type(table, *ty)?;
            stack.push(*ty);
        }
        InstructionV2::Local(slot, _) => effects.write(*slot, false),
        InstructionV2::LoadLocal(slot) => stack.push(local_type(locals, *slot)?),
        InstructionV2::StoreLocal(slot) => {
            let ty = local_type(locals, *slot)?;
            pop_expect(stack, ty)?;
            effects.write(*slot, true);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

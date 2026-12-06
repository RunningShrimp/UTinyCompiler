use utiny_core::diagnostic::DiagnosticResult;

use super::helpers::*;
use crate::v2::inst::*;
use crate::v2::types::*;

pub(super) fn verify_defer_ops(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
    func: &FunctionIrV2,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::DeferPush {
            func_ty,
            recover_block,
        } => {
            let resolved = table.unwrap_named(*func_ty);
            let TypeKind::Func {
                params, results, ..
            } = require_type(table, resolved)?
            else {
                return Err(invalid("E-IR-TYPE", "DeferPush requires Func TypeId"));
            };
            if !params.is_empty() || !results.is_empty() {
                return Err(invalid(
                    "E-IR-TYPE",
                    "DeferPush requires a zero-parameter, zero-result thunk Func TypeId",
                ));
            }
            if let Some(rb) = recover_block {
                if *rb >= func.blocks.len() {
                    return Err(invalid(
                        "E-IR-JUMP",
                        "DeferPush recover_block does not refer to a valid block",
                    ));
                }
            }
            pop_expect(stack, *func_ty)?;
        }
        InstructionV2::DeferRun { source } => {
            check_span(source)?;
        }
        InstructionV2::PanicAt { any_ty, source } => {
            check_span(source)?;
            let resolved = table.unwrap_named(*any_ty);
            if !matches!(require_type(table, resolved)?, TypeKind::Interface { .. }) {
                return Err(invalid("E-IR-TYPE", "PanicAt requires Interface TypeId"));
            }
            pop_expect(stack, *any_ty)?;
        }
        InstructionV2::Recover { any_ty } => {
            let resolved = table.unwrap_named(*any_ty);
            if !matches!(require_type(table, resolved)?, TypeKind::Interface { .. }) {
                return Err(invalid("E-IR-TYPE", "Recover requires Interface TypeId"));
            }
            stack.push(*any_ty);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub(super) fn verify_exception_ops(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
    func: &FunctionIrV2,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::CleanupPush { func_ty } => {
            let resolved = table.unwrap_named(*func_ty);
            let TypeKind::Func {
                params, results, ..
            } = require_type(table, resolved)?
            else {
                return Err(invalid("E-IR-CLEANUP", "CleanupPush requires Func TypeId"));
            };
            if !params.is_empty() || !results.is_empty() {
                return Err(invalid(
                    "E-IR-CLEANUP",
                    "CleanupPush requires a zero-parameter, zero-result Func TypeId",
                ));
            }
            pop_expect(stack, *func_ty)?;
        }
        InstructionV2::TryPush {
            catch_block,
            exc_ty,
        } => {
            if *catch_block >= func.blocks.len() {
                return Err(invalid(
                    "E-IR-EXCEPTION",
                    "TryPush catch_block index out of bounds",
                ));
            }
            if require_type(table, *exc_ty).is_err()
                || matches!(table.get(*exc_ty), Some(TypeKind::Unit))
            {
                return Err(invalid(
                    "E-IR-EXCEPTION",
                    "TryPush exc_ty must be a valid non-unit TypeId",
                ));
            }
            if !stack.is_empty() {
                return Err(invalid(
                    "E-IR-EXCEPTION",
                    "TryPush must be executed at operand stack depth 0",
                ));
            }
        }
        InstructionV2::TryPop => {}
        InstructionV2::ThrowAt { exc_ty, source } => {
            check_span(source)?;
            if require_type(table, *exc_ty).is_err()
                || matches!(table.get(*exc_ty), Some(TypeKind::Unit))
            {
                return Err(invalid(
                    "E-IR-EXCEPTION",
                    "ThrowAt exc_ty must be a valid non-unit TypeId",
                ));
            }
            pop_expect(stack, *exc_ty)?;
        }
        InstructionV2::CatchValue { exc_ty } => {
            if require_type(table, *exc_ty).is_err()
                || matches!(table.get(*exc_ty), Some(TypeKind::Unit))
            {
                return Err(invalid(
                    "E-IR-EXCEPTION",
                    "CatchValue exc_ty must be a valid non-unit TypeId",
                ));
            }
            stack.push(*exc_ty);
        }
        InstructionV2::RethrowAt { source } => {
            check_span(source)?;
        }
        InstructionV2::ClearException => {}
        _ => return Ok(false),
    }
    Ok(true)
}

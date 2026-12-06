use utiny_core::diagnostic::DiagnosticResult;

use super::helpers::*;
use crate::v2::inst::*;
use crate::v2::types::*;

pub(super) fn verify_calls(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
    functions: &[FunctionIrV2],
    imports: Option<&[(Vec<TypeId>, Vec<TypeId>)]>,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::CallDirect { function } => {
            let callee = functions
                .get(*function)
                .ok_or_else(|| invalid("E-IR-CALL", "call refers to a missing function"))?;
            for &param_ty in callee.params.iter().rev() {
                pop_expect(stack, param_ty)?;
            }
            for &ret_ty in &callee.results {
                stack.push(ret_ty);
            }
        }
        InstructionV2::CallExtern { import_idx } => {
            let Some(imps) = imports else {
                return Err(invalid(
                    "E-IR-CALL",
                    "unlinked CallExtern is forbidden in whole-program IR v2",
                ));
            };
            let (params, results) = imps
                .get(*import_idx)
                .ok_or_else(|| invalid("E-IR-CALL", "CallExtern import_idx out of bounds"))?;
            for &param_ty in params.iter().rev() {
                pop_expect(stack, param_ty)?;
            }
            for &ret_ty in results {
                stack.push(ret_ty);
            }
        }
        InstructionV2::CallIndirectAt { func_ty, source } => {
            check_span(source)?;
            let TypeKind::Func {
                params, results, ..
            } = require_type(table, *func_ty)?
            else {
                return Err(invalid(
                    "E-IR-TYPE",
                    "CallIndirectAt requires a Func TypeId",
                ));
            };
            for &p in params.iter().rev() {
                pop_expect(stack, p)?;
            }
            pop_expect(stack, *func_ty)?;
            for &r in results {
                stack.push(r);
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

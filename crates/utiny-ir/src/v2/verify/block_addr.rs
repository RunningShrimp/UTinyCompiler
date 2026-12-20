//! r14 card 3: the GNU frame/return address builtins. Both take no operands
//! and push a pointer result (`void *`); `level` is a constant frame index.

use utiny_core::diagnostic::DiagnosticResult;

use super::helpers::*;
use crate::v2::inst::*;
use crate::v2::types::*;

pub(super) fn verify_addr_builtin(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<bool> {
    match inst {
        InstructionV2::FrameAddr { ptr_ty, source, .. }
        | InstructionV2::ReturnAddr { ptr_ty, source, .. } => {
            check_span(source)?;
            match table.get(table.unwrap_named(*ptr_ty)) {
                Some(TypeKind::Pointer { .. }) => {}
                _ => {
                    return Err(invalid(
                        "E-IR-TYPE",
                        "FrameAddr/ReturnAddr result type must be a pointer",
                    ));
                }
            }
            stack.push(*ptr_ty);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

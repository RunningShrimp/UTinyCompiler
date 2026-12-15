use utiny_core::diagnostic::DiagnosticResult;

use super::helpers::*;
use crate::v2::inst::*;
use crate::v2::types::*;

/// `AsmAt` consumes one stack slot per operand and produces nothing: output
/// operands carry the pointer written through, input operands carry the value
/// read. The instruction stays an opaque leaf - every mid-end pass treats it
/// as an effect barrier and the VM refuses to execute it (E-VM-ASM).
pub(super) fn verify_asm(
    inst: &InstructionV2,
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
) -> DiagnosticResult<bool> {
    let (operands, source) = match inst {
        InstructionV2::AsmAt {
            operands, source, ..
        } => (operands, source),
        _ => return Ok(false),
    };
    check_span(source)?;
    for op in operands.iter().rev() {
        if op.is_output {
            // Output operands carry the pointee TypeId and arrive on the
            // stack as the pointer the asm writes through (parse side
            // interns `lower_addr_of`'s Pointer.target).
            let slot = stack.pop().ok_or_else(stack_err)?;
            match require_type(table, slot)? {
                TypeKind::Pointer { target, .. } if *target == op.ty => {}
                _ => {
                    return Err(invalid(
                        "E-IR-TYPE",
                        "asm output operand must be a pointer to the storage the asm writes through",
                    ));
                }
            }
        } else {
            pop_expect(stack, op.ty)?;
        }
    }
    Ok(true)
}

use utiny_core::diagnostic::DiagnosticResult;

use super::helpers::*;
use crate::v2::inst::*;
use crate::v2::types::*;

/// `AsmAt` consumes one stack slot per operand and produces nothing: output
/// operands carry the pointer written through, input operands carry the value
/// read. An aggregate `m` input that addresses an lvalue carries the pointer
/// to its storage; a non-lvalue aggregate keeps the value copy. The
/// instruction stays an opaque leaf - every mid-end pass treats it as an
/// effect barrier and the VM refuses to execute it (E-VM-ASM).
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
        } else if matches!(require_type(table, op.ty)?, TypeKind::Array { .. }) {
            // Array memory inputs lower to the array object's address, like
            // output operands: the stack slot is the pointer to `op.ty`, not
            // an array value.
            let slot = stack.pop().ok_or_else(stack_err)?;
            match require_type(table, slot)? {
                TypeKind::Pointer { target, .. } if *target == op.ty => {}
                _ => {
                    return Err(invalid(
                        "E-IR-TYPE",
                        "asm array memory input must be a pointer to the array type",
                    ));
                }
            }
        } else if matches!(
            require_type(table, op.ty)?,
            TypeKind::Struct { .. } | TypeKind::Union { .. }
        ) {
            // A lvalue struct/union `m` input lowers to the address of the
            // object (`lower_addr_of`), so the stack slot is the pointer to
            // `op.ty`; a non-lvalue aggregate input keeps the value copy and
            // arrives as the aggregate value itself. Constraints other than
            // the exact `m` stay rejected by LIR.
            let slot = stack.pop().ok_or_else(stack_err)?;
            let is_address = matches!(
                require_type(table, slot)?,
                TypeKind::Pointer { target, .. } if *target == op.ty
            );
            if !is_address && slot != op.ty {
                return Err(invalid(
                    "E-IR-TYPE",
                    "asm aggregate input must be the aggregate value or a pointer to it",
                ));
            }
        } else {
            pop_expect(stack, op.ty)?;
        }
    }
    Ok(true)
}

/// AG-2 block-level `asm goto` pairing: an `AsmGoto` terminator must follow
/// an `AsmAt` instruction in the same block (the asm statement itself), carry
/// exactly one target per source label, and the source labels must be unique
/// within it. Plain asm (any other terminator) is unconstrained here.
pub(super) fn verify_asm_goto_pairing(block: &BlockIrV2) -> DiagnosticResult<()> {
    let TerminatorV2::AsmGoto { targets, labels } = &block.terminator else {
        return Ok(());
    };
    if targets.len() != labels.len() {
        return Err(invalid(
            "E-IR-ASM-GOTO",
            "the asm_goto terminator must carry exactly one target per source label",
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for label in labels {
        if !seen.insert(label.as_str()) {
            return Err(invalid(
                "E-IR-ASM-GOTO",
                "asm_goto source labels must be unique within one terminator",
            ));
        }
    }
    match block.instructions.last() {
        Some(InstructionV2::AsmAt { .. }) => Ok(()),
        _ => Err(invalid(
            "E-IR-ASM-GOTO",
            "an asm_goto terminator must directly follow an asm instruction in the same block",
        )),
    }
}

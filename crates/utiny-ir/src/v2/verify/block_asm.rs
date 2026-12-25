use utiny_core::diagnostic::DiagnosticResult;

use super::helpers::*;
use crate::v2::inst::*;
use crate::v2::types::*;

/// `AsmAt` consumes one stack slot per operand and produces nothing. Output
/// operands and exact-`"m"` input operands carry a pointer to `op.ty`: the
/// output writes through it, and an `"m"` input addresses the original lvalue
/// object (`lower_addr_of`), matching clang/GCC. Only the C11 native frontend
/// emits `AsmAt`; every exact-`"m"` input takes that address path (arrays,
/// struct/union lvalues, and scalar/pointer lvalues) and non-lvalue `"m"`
/// inputs are rejected during lowering, so no value-form `"m"` input exists.
/// Inputs with any other constraint keep the value slot. The instruction
/// stays an opaque leaf - every mid-end pass treats it as an effect barrier
/// and the VM refuses to execute it (E-VM-ASM).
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
            expect_pointer_to_operand(
                stack,
                table,
                op.ty,
                "asm output operand must be a pointer to the storage the asm writes through",
            )?;
        } else if op.constraint == "m" {
            expect_pointer_to_operand(
                stack,
                table,
                op.ty,
                "asm memory input must be a pointer to the operand type",
            )?;
        } else {
            pop_expect(stack, op.ty)?;
        }
    }
    Ok(true)
}

fn expect_pointer_to_operand(
    stack: &mut Vec<TypeId>,
    table: &TypeTable,
    ty: TypeId,
    message: &str,
) -> DiagnosticResult<()> {
    let slot = stack.pop().ok_or_else(stack_err)?;
    match require_type(table, slot)? {
        TypeKind::Pointer { target, .. } if *target == ty => Ok(()),
        _ => Err(invalid("E-IR-TYPE", message)),
    }
}

/// AG-2 block-level `asm goto` pairing: an `AsmGoto` terminator must follow
/// an `AsmAt` instruction in the same block (the asm statement itself), carry
/// exactly one target per source label, the source labels must be unique
/// within it, and the fallthrough block must exist in the function. Plain asm
/// (any other terminator) is unconstrained here.
pub(super) fn verify_asm_goto_pairing(
    block: &BlockIrV2,
    block_count: usize,
) -> DiagnosticResult<()> {
    let TerminatorV2::AsmGoto {
        targets,
        labels,
        fallthrough,
    } = &block.terminator
    else {
        return Ok(());
    };
    if *fallthrough >= block_count {
        return Err(invalid(
            "E-IR-JUMP",
            "asm_goto fallthrough does not refer to a block",
        ));
    }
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

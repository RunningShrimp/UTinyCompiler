//! r19-c1j1: spill protocol for asm operands whose expression can branch.
//!
//! One asm statement's operands are lowered in order and each leaves its
//! value on the IR operand stack for `AsmAt`. A branching operand (`?:`,
//! `&&`, `||`, a statement expression, a subscript with a branching index)
//! emits a terminator inside the current block, and the verifier requires the
//! stack to hold only that terminator's own operands. Every earlier operand
//! value must therefore be spilled to a temporary local before such an
//! operand is lowered and reloaded in operand order afterwards, exactly like
//! `lower_call_args` does for call arguments. Non-branching operand lists
//! never allocate a slot, so the generated IR and C stay byte-identical.

use super::*;

/// The operand value types currently held on the IR operand stack by the asm
/// statement being lowered, in operand order.
pub(super) struct AsmOperandSpill {
    types: Vec<C11Type>,
}

impl AsmOperandSpill {
    pub(super) fn new() -> Self {
        Self { types: Vec::new() }
    }
}

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Before lowering an operand whose expression `can_branch`, spills every
    /// earlier operand value still on the stack to a temporary local. Returns
    /// the slots in operand order (empty when nothing was spilled) for
    /// `finish_asm_operand` to reload.
    pub(super) fn spill_asm_operands_before(
        &mut self,
        spill: &mut AsmOperandSpill,
        expr: &Expr,
        span: &Range<usize>,
    ) -> C11Result<Vec<usize>> {
        if spill.types.is_empty() || !expr.can_branch() || self.current.is_none() {
            return Ok(Vec::new());
        }
        let mut slots = Vec::with_capacity(spill.types.len());
        for ty in &spill.types {
            slots.push(self.alloc_slot(ty, span.clone())?);
        }
        // `StoreLocal` pops the top of the stack: store in reverse operand
        // order so each value lands in its own operand's slot.
        for slot in slots.iter().rev() {
            self.emit(InstructionV2::StoreLocal(*slot));
        }
        Ok(slots)
    }

    /// Records this operand's value type and, when `spilled_slots` is
    /// non-empty, spills the operand's own value too and reloads every
    /// operand value in order so `AsmAt` sees the same stack as for a
    /// non-branching operand list.
    pub(super) fn finish_asm_operand(
        &mut self,
        spill: &mut AsmOperandSpill,
        spilled_slots: Vec<usize>,
        value_ty: &C11Type,
        span: &Range<usize>,
    ) -> C11Result<()> {
        if !spilled_slots.is_empty() {
            let own = self.alloc_slot(value_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(own));
            for slot in &spilled_slots {
                self.emit(InstructionV2::LoadLocal(*slot));
            }
            self.emit(InstructionV2::LoadLocal(own));
        }
        spill.types.push(value_ty.clone());
        Ok(())
    }
}

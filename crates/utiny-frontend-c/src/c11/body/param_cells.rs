//! W13-A split: the prologue that spills addressed parameters into stack
//! cells, moved out of `lower_impl_fn.rs` to keep that file within the
//! 300-line budget.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Spills any function parameter whose address is taken (`&param`) into a
    /// stack cell: the slot becomes the cell pointer with `is_stack_cell` set,
    /// so `&param` yields the cell address and reads load through it.
    pub(super) fn spill_addressed_params(&mut self, def: &FunctionDecl) -> C11Result<()> {
        for (slot, param) in def.params.iter().enumerate() {
            if !self.addressed.contains(&param.name) {
                continue;
            }
            let cell_ptr_ty = C11Type::Pointer {
                target: Box::new(param.ty.clone()),
                quals: Qualifiers::default(),
            };
            let cell_ptr_ir = self.env.intern_ir(&cell_ptr_ty);
            let cell_slot = self.alloc_persistent_slot(&cell_ptr_ty, param.span.clone())?;
            self.emit(InstructionV2::StackAllocAt {
                ptr_ty: cell_ptr_ir,
                count_on_stack: false,
                readonly: false,
                source: self.span(&param.span),
            });
            self.emit(InstructionV2::StoreLocal(cell_slot));
            self.emit(InstructionV2::LoadLocal(cell_slot));
            self.emit(InstructionV2::LoadLocal(slot));
            self.emit(InstructionV2::StorePtrAt {
                ptr_ty: cell_ptr_ir,
                volatile: param.quals.is_volatile,
                atomic: param.quals.is_atomic,
                source: self.span(&param.span),
            });
            if let Some(loc) = self.scopes[0].get_mut(&param.name) {
                loc.slot = cell_slot;
                loc.is_stack_cell = true;
            }
        }
        Ok(())
    }
}

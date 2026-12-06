use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lower an ISO C23 `auto name = expr;` local. The type is inferred from
    /// the initializer; a variable that is addressed or holds an aggregate is
    /// wrapped in a slot cell like any other such local.
    pub(super) fn lower_auto_inferred_local(&mut self) -> C11Result<String> {
        let (name, span) = self.expect_ident()?;
        self.expect_sym("=")?;
        let init_expr = self.parse_expr_no_comma()?;
        let init_ty = self.lower_expr(&init_expr)?;
        let needs_cell = self.addressed.contains(&name)
            || matches!(init_ty, C11Type::Array(..) | C11Type::Union(_));
        if needs_cell {
            let cell_ptr_ty = C11Type::Pointer {
                target: Box::new(init_ty.clone()),
                quals: Qualifiers::default(),
            };
            let cell_ptr_ir = self.env.intern_ir(&cell_ptr_ty);
            let tmp_val = self.alloc_slot(&init_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(tmp_val));
            let slot = self.alloc_slot(&cell_ptr_ty, span.clone())?;
            self.emit(InstructionV2::StackAllocAt {
                ptr_ty: cell_ptr_ir,
                count_on_stack: false,
                readonly: false,
                source: self.span(&span),
            });
            self.emit(InstructionV2::StoreLocal(slot));
            self.emit(InstructionV2::LoadLocal(slot));
            self.emit(InstructionV2::LoadLocal(tmp_val));
            self.emit(InstructionV2::StorePtrAt {
                ptr_ty: cell_ptr_ir,
                volatile: false,
                atomic: false,
                source: self.span(&span),
            });
            self.register_local(
                name.clone(),
                slot,
                init_ty,
                Qualifiers::default(),
                true,
                false,
                InitState::Initialized,
                false,
                None,
                span,
            )?;
        } else {
            let slot = self.alloc_slot(&init_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(slot));
            self.register_local(
                name.clone(),
                slot,
                init_ty,
                Qualifiers::default(),
                false,
                false,
                InitState::Initialized,
                false,
                None,
                span,
            )?;
        }
        Ok(name)
    }
}

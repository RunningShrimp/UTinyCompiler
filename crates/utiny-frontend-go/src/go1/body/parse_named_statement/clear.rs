use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    /// Handles a `clear(map_or_slice)` statement.
    pub(super) fn parse_clear_stmt(&mut self, first: &Token<'a>) -> Go1Result<()> {
        let arg = self.parse_expr(1)?;
        let end = self
            .cursor
            .peek()
            .map_or(self.cursor.source_len, |t| t.span.end);
        self.cursor.expect(")")?;
        let ty = arg.concrete_ty();
        let sp = self.span(&(first.span.start..end));
        match self.env.underlying(&ty).clone() {
            GoType::Map(kty, vty) => {
                if self.emit_ir && self.current_block.is_some() {
                    let map_under = GoType::Map(kty.clone(), vty.clone());
                    let map_ir = self.env.intern_ir(&map_under);
                    let keys_slice_ty = GoType::Slice(kty);
                    let vals_slice_ty = GoType::Slice(vty);
                    let keys_ir = self.env.intern_ir(&keys_slice_ty);
                    let vals_ir = self.env.intern_ir(&vals_slice_ty);
                    let i64_id = self.env.table.i64_id();
                    let map_slot = self.new_local(&map_under, arg.span.clone())?;
                    self.emit_expr(&arg, &ty)?;
                    self.emit_unwrap_to_underlying(&ty);
                    self.emit(InstructionV2::StoreLocal(map_slot));
                    let keys_slot = self.new_local(&keys_slice_ty, arg.span.clone())?;
                    let vals_slot = self.new_local(&vals_slice_ty, arg.span.clone())?;
                    self.emit(InstructionV2::LoadLocal(map_slot));
                    self.emit(InstructionV2::MapEntriesAt {
                        map_ty: map_ir,
                        keys_slice_ty: keys_ir,
                        vals_slice_ty: vals_ir,
                        source: sp.clone(),
                    });
                    self.emit(InstructionV2::StoreLocal(vals_slot));
                    self.emit(InstructionV2::StoreLocal(keys_slot));
                    let len_slot = self.new_local(&GoType::Int, arg.span.clone())?;
                    self.emit(InstructionV2::LoadLocal(keys_slot));
                    self.emit(InstructionV2::SliceLen(keys_ir));
                    self.emit(InstructionV2::StoreLocal(len_slot));
                    let idx_slot = self.new_local(&GoType::Int, arg.span.clone())?;
                    self.emit(InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0,
                    });
                    self.emit(InstructionV2::StoreLocal(idx_slot));
                    let head = self.current_block.map(|_| self.new_block());
                    let body_b = self.current_block.map(|_| self.new_block());
                    let done_b = self.current_block.map(|_| self.new_block());
                    self.jump_to(head);
                    self.current_block = head;
                    self.emit(InstructionV2::LoadLocal(idx_slot));
                    self.emit(InstructionV2::LoadLocal(len_slot));
                    self.emit(InstructionV2::CompareAt {
                        ty: i64_id,
                        op: CompareOpV2::Lt,
                        source: sp.clone(),
                    });
                    if let (Some(b), Some(d)) = (body_b, done_b) {
                        self.end_block(TerminatorV2::Branch {
                            if_true: b,
                            if_false: d,
                        });
                    }
                    self.current_block = body_b;
                    self.emit(InstructionV2::LoadLocal(map_slot));
                    self.emit(InstructionV2::LoadLocal(keys_slot));
                    self.emit(InstructionV2::LoadLocal(idx_slot));
                    self.emit(InstructionV2::SliceGetAt {
                        slice_ty: keys_ir,
                        source: sp.clone(),
                    });
                    self.emit(InstructionV2::MapDeleteAt {
                        map_ty: map_ir,
                        source: sp.clone(),
                    });
                    self.emit(InstructionV2::LoadLocal(idx_slot));
                    self.emit(InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 1,
                    });
                    self.emit(InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::Wrapping,
                        source: sp,
                    });
                    self.emit(InstructionV2::StoreLocal(idx_slot));
                    self.jump_to(head);
                    self.current_block = done_b;
                }
                Ok(())
            }
            GoType::Slice(ety) => {
                if self.emit_ir && self.current_block.is_some() {
                    let sir = self.env.intern_ir(&GoType::Slice(ety.clone()));
                    let eir = self.env.intern_ir(&ety);
                    let i64_id = self.env.table.i64_id();
                    let s_slot = self.new_local(&GoType::Slice(ety), arg.span.clone())?;
                    self.emit_expr(&arg, &ty)?;
                    self.emit_unwrap_to_underlying(&ty);
                    self.emit(InstructionV2::StoreLocal(s_slot));
                    let len_slot = self.new_local(&GoType::Int, arg.span.clone())?;
                    self.emit(InstructionV2::LoadLocal(s_slot));
                    self.emit(InstructionV2::SliceLen(sir));
                    self.emit(InstructionV2::StoreLocal(len_slot));
                    let idx_slot = self.new_local(&GoType::Int, arg.span.clone())?;
                    self.emit(InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 0,
                    });
                    self.emit(InstructionV2::StoreLocal(idx_slot));
                    let head = self.current_block.map(|_| self.new_block());
                    let body_b = self.current_block.map(|_| self.new_block());
                    let done_b = self.current_block.map(|_| self.new_block());
                    self.jump_to(head);
                    self.current_block = head;
                    self.emit(InstructionV2::LoadLocal(idx_slot));
                    self.emit(InstructionV2::LoadLocal(len_slot));
                    self.emit(InstructionV2::CompareAt {
                        ty: i64_id,
                        op: CompareOpV2::Lt,
                        source: sp.clone(),
                    });
                    if let (Some(b), Some(d)) = (body_b, done_b) {
                        self.end_block(TerminatorV2::Branch {
                            if_true: b,
                            if_false: d,
                        });
                    }
                    self.current_block = body_b;
                    self.emit(InstructionV2::LoadLocal(s_slot));
                    self.emit(InstructionV2::LoadLocal(idx_slot));
                    self.emit(InstructionV2::ZeroInit(eir));
                    self.emit(InstructionV2::SliceSetAt {
                        slice_ty: sir,
                        source: sp.clone(),
                    });
                    self.emit(InstructionV2::LoadLocal(idx_slot));
                    self.emit(InstructionV2::ConstInt {
                        ty: i64_id,
                        bits: 1,
                    });
                    self.emit(InstructionV2::IntOpAt {
                        ty: i64_id,
                        op: IntOp::Add,
                        overflow: OverflowMode::Wrapping,
                        source: sp,
                    });
                    self.emit(InstructionV2::StoreLocal(idx_slot));
                    self.jump_to(head);
                    self.current_block = done_b;
                }
                Ok(())
            }
            _ => Err(go1_error(
                self.cursor.file,
                arg.span,
                "E-TYPE-ARGUMENT",
                "type_check",
                "clear() requires a map or slice argument",
            )),
        }
    }
}

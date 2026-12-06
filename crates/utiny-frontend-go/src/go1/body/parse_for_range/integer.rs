use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn parse_range_integer(
        &mut self,
        coll: &Expr,
        coll_ty: GoType,
        under: GoType,
        rspan: std::ops::Range<usize>,
        i64_id: TypeId,
        key_var: Option<Option<&'a Token<'a>>>,
        _val_var: Option<Option<&'a Token<'a>>>,
        is_short: bool,
    ) -> Go1Result<bool> {
        // Go 1.22: `for i := range N` / `for range N` (range over integer)
        if under.is_integer() {
            let n_slot = self.new_local(&GoType::Int, rspan.clone())?;
            let idx_slot = self.new_local(&GoType::Int, rspan.clone())?;
            self.emit_expr(coll, &coll_ty)?;
            self.emit_unwrap_to_underlying(&coll_ty);
            let under_ir = self.env.intern_ir(&under);
            if under_ir != i64_id {
                self.emit(InstructionV2::CastAt {
                    from: under_ir,
                    to: i64_id,
                    mode: CastMode::IntToInt,
                    source: self.span(&rspan),
                });
            }
            self.emit(InstructionV2::StoreLocal(n_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: 0,
            });
            self.emit(InstructionV2::StoreLocal(idx_slot));
            let head = self.current_block.map(|_| self.new_block());
            let body_blk = self.current_block.map(|_| self.new_block());
            let post_blk = self.current_block.map(|_| self.new_block());
            let mut exit_blk = self.current_block.map(|_| self.new_block());
            self.jump_to(head);

            self.current_block = head;
            self.emit(InstructionV2::LoadLocal(idx_slot));
            self.emit(InstructionV2::LoadLocal(n_slot));
            self.emit(InstructionV2::CompareAt {
                ty: i64_id,
                op: CompareOpV2::Lt,
                source: self.span(&rspan),
            });
            if let (Some(b), Some(e)) = (body_blk, exit_blk) {
                self.end_block(TerminatorV2::Branch {
                    if_true: b,
                    if_false: e,
                });
            }
            self.loops.push(LoopCtx {
                continue_block: post_blk,
                breaks: Vec::new(),
                has_break: false,
                label: self.pending_label.take(),
            });
            self.current_block = body_blk;
            self.scopes.push(BTreeMap::new());
            self.local_consts.push(BTreeMap::new());
            if let Some(Some(ktok)) = key_var {
                self.emit(InstructionV2::LoadLocal(idx_slot));
                if under_ir != i64_id {
                    self.emit(InstructionV2::CastAt {
                        from: i64_id,
                        to: under_ir,
                        mode: CastMode::IntToInt,
                        source: self.span(&ktok.span),
                    });
                }
                if is_short {
                    self.store_new_local_from_stack(ktok, coll_ty.clone())?;
                } else {
                    let loc = self.lookup_local(ktok)?;
                    self.store_existing_local_from_stack(&loc, &ktok.span)?;
                }
            }
            self.parse_block_contents()?;
            self.scopes.pop();
            self.local_consts.pop();
            self.jump_to(post_blk);

            self.current_block = post_blk;
            self.emit(InstructionV2::LoadLocal(idx_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: 1,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i64_id,
                op: IntOp::Add,
                overflow: OverflowMode::Wrapping,
                source: self.span(&rspan),
            });
            self.emit(InstructionV2::StoreLocal(idx_slot));
            self.jump_to(head);

            let ctx = self.loops.pop().expect("loop ctx");
            if !ctx.breaks.is_empty() {
                let target = *exit_blk.get_or_insert_with(|| self.new_block());
                for b in ctx.breaks {
                    self.blocks[b].terminator = TerminatorV2::Jump { target };
                }
            }
            self.current_block = exit_blk;
            self.scopes.pop();
            self.local_consts.pop();
            return Ok(false);
        }
        unreachable!("integer ranges are dispatched by parse_for_range")
    }
}

use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn parse_range_string(
        &mut self,
        coll: &Expr,
        coll_ty: GoType,
        under: GoType,
        rspan: std::ops::Range<usize>,
        i64_id: TypeId,
        key_var: Option<Option<&'a Token<'a>>>,
        val_var: Option<Option<&'a Token<'a>>>,
        is_short: bool,
    ) -> Go1Result<bool> {
        // Go Core: `for idx, r := range str` (UTF-8 rune iteration with exact byte indices)
        if under == GoType::String {
            let s_slot = self.new_local(&GoType::String, rspan.clone())?;
            let len_slot = self.new_local(&GoType::Int, rspan.clone())?;
            let idx_slot = self.new_local(&GoType::Int, rspan.clone())?;
            let rune_slot = self.new_local(&GoType::Int32, rspan.clone())?;
            let width_slot = self.new_local(&GoType::Int, rspan.clone())?;
            self.emit_expr(coll, &coll_ty)?;
            self.emit_unwrap_to_underlying(&coll_ty);
            self.emit(InstructionV2::StoreLocal(s_slot));
            self.emit(InstructionV2::LoadLocal(s_slot));
            self.emit(InstructionV2::StringLen);
            self.emit(InstructionV2::StoreLocal(len_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: 0,
            });
            self.emit(InstructionV2::StoreLocal(idx_slot));

            let head = self.current_block.map(|_| self.new_block());
            let decode_blk = self.current_block.map(|_| self.new_block());
            let body_blk = self.current_block.map(|_| self.new_block());
            let post_blk = self.current_block.map(|_| self.new_block());
            let mut exit_blk = self.current_block.map(|_| self.new_block());
            self.jump_to(head);

            self.current_block = head;
            self.emit(InstructionV2::LoadLocal(idx_slot));
            self.emit(InstructionV2::LoadLocal(len_slot));
            self.emit(InstructionV2::CompareAt {
                ty: i64_id,
                op: CompareOpV2::Lt,
                source: self.span(&rspan),
            });
            if let (Some(d), Some(e)) = (decode_blk, exit_blk) {
                self.end_block(TerminatorV2::Branch {
                    if_true: d,
                    if_false: e,
                });
            }
            let src_sp = self.span(&rspan);
            self.emit_utf8_decode(
                decode_blk, body_blk, s_slot, idx_slot, rune_slot, width_slot, &rspan,
            )?;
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
                if is_short {
                    self.store_new_local_from_stack(ktok, GoType::Int)?;
                } else {
                    let loc = self.lookup_local(ktok)?;
                    self.store_existing_local_from_stack(&loc, &ktok.span)?;
                }
            }
            if let Some(Some(vtok)) = val_var {
                self.emit(InstructionV2::LoadLocal(rune_slot));
                if is_short {
                    self.store_new_local_from_stack(vtok, GoType::Int32)?;
                } else {
                    let loc = self.lookup_local(vtok)?;
                    self.store_existing_local_from_stack(&loc, &vtok.span)?;
                }
            }
            self.parse_block_contents()?;
            self.scopes.pop();
            self.local_consts.pop();
            self.jump_to(post_blk);

            self.current_block = post_blk;
            self.emit(InstructionV2::LoadLocal(idx_slot));
            self.emit(InstructionV2::LoadLocal(width_slot));
            self.emit(InstructionV2::IntOpAt {
                ty: i64_id,
                op: IntOp::Add,
                overflow: OverflowMode::Wrapping,
                source: src_sp,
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
        unreachable!("string ranges are dispatched by parse_for_range")
    }
}

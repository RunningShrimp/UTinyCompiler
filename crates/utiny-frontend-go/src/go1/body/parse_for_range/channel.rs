use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn parse_range_channel(
        &mut self,
        coll: &Expr,
        coll_ty: GoType,
        under: GoType,
        rspan: std::ops::Range<usize>,
        _i64_id: TypeId,
        key_var: Option<Option<&'a Token<'a>>>,
        _val_var: Option<Option<&'a Token<'a>>>,
        is_short: bool,
    ) -> Go1Result<bool> {
        if let GoType::Chan(elem_ty, dir) = under.clone() {
            if dir == ChanDir::SendOnly {
                return Err(go1_error(
                    self.cursor.file,
                    rspan,
                    "E-TYPE-CHAN-DIR",
                    "type_check",
                    "cannot range over send-only channel",
                ));
            }
            let ch_slot = self.new_local(&under, rspan.clone())?;
            self.emit_expr(coll, &coll_ty)?;
            self.emit_unwrap_to_underlying(&coll_ty);
            self.emit(InstructionV2::StoreLocal(ch_slot));
            let cir = self.env.intern_ir(&under);
            let head = self.current_block.map(|_| self.new_block());
            let body_blk = self.current_block.map(|_| self.new_block());
            let mut exit_blk = self.current_block.map(|_| self.new_block());
            self.jump_to(head);

            self.current_block = head;
            let recv_slot = self.new_local(&elem_ty, rspan.clone())?;
            let ok_slot = self.new_local(&GoType::Bool, rspan.clone())?;
            self.emit(InstructionV2::LoadLocal(ch_slot));
            self.emit(InstructionV2::ChanRecvAt {
                chan_ty: cir,
                checked: true,
                source: self.span(&rspan),
            });
            self.emit(InstructionV2::StoreLocal(ok_slot));
            self.emit(InstructionV2::StoreLocal(recv_slot));
            self.emit(InstructionV2::LoadLocal(ok_slot));
            if let (Some(b), Some(e)) = (body_blk, exit_blk) {
                self.end_block(TerminatorV2::Branch {
                    if_true: b,
                    if_false: e,
                });
            }

            self.loops.push(LoopCtx {
                continue_block: head,
                breaks: Vec::new(),
                has_break: false,
                label: self.pending_label.take(),
            });
            self.current_block = body_blk;
            self.scopes.push(BTreeMap::new());
            self.local_consts.push(BTreeMap::new());
            if let Some(Some(ktok)) = key_var {
                self.emit(InstructionV2::LoadLocal(recv_slot));
                if is_short {
                    self.store_new_local_from_stack(ktok, *elem_ty)?;
                } else {
                    let loc = self.lookup_local(ktok)?;
                    self.store_existing_local_from_stack(&loc, &ktok.span)?;
                }
            }
            self.parse_block_contents()?;
            self.scopes.pop();
            self.local_consts.pop();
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
        unreachable!("channel ranges are dispatched by parse_for_range")
    }
}

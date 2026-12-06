use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn parse_range_map_slice(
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
        let (keys_slot, vals_slot, len_slot, key_ty, val_ty, is_map, slice_elem_ty) = match under {
            GoType::Map(kty, vty) => {
                let ks_ty = GoType::Slice(kty.clone());
                let vs_ty = GoType::Slice(vty.clone());
                let ks_ir = self.env.intern_ir(&ks_ty);
                let vs_ir = self.env.intern_ir(&vs_ty);
                let map_ir = self.env.intern_ir(&GoType::Map(kty.clone(), vty.clone()));
                let kslot = self.new_local(&ks_ty, rspan.clone())?;
                let vslot = self.new_local(&vs_ty, rspan.clone())?;
                let lslot = self.new_local(&GoType::Int, rspan.clone())?;
                self.emit_expr(coll, &coll_ty)?;
                self.emit_unwrap_to_underlying(&coll_ty);
                self.emit(InstructionV2::MapEntriesAt {
                    map_ty: map_ir,
                    keys_slice_ty: ks_ir,
                    vals_slice_ty: vs_ir,
                    source: self.span(&rspan),
                });
                self.emit(InstructionV2::StoreLocal(vslot));
                self.emit(InstructionV2::StoreLocal(kslot));
                self.emit(InstructionV2::LoadLocal(kslot));
                self.emit(InstructionV2::SliceLen(ks_ir));
                self.emit(InstructionV2::StoreLocal(lslot));
                (Some(kslot), Some(vslot), lslot, *kty, *vty, true, None)
            }
            GoType::Slice(ety) => {
                let s_ty = GoType::Slice(ety.clone());
                let s_ir = self.env.intern_ir(&s_ty);
                let sslot = self.new_local(&s_ty, rspan.clone())?;
                let lslot = self.new_local(&GoType::Int, rspan.clone())?;
                self.emit_expr(coll, &coll_ty)?;
                self.emit_unwrap_to_underlying(&coll_ty);
                self.emit(InstructionV2::StoreLocal(sslot));
                self.emit(InstructionV2::LoadLocal(sslot));
                self.emit(InstructionV2::SliceLen(s_ir));
                self.emit(InstructionV2::StoreLocal(lslot));
                (
                    None,
                    Some(sslot),
                    lslot,
                    GoType::Int,
                    *ety.clone(),
                    false,
                    Some(*ety),
                )
            }
            _ => {
                return Err(go1_error(
                    self.cursor.file,
                    rspan,
                    "E-TYPE-RANGE",
                    "type_check",
                    format!("cannot range over type {}", self.env.display_name(&coll_ty)),
                ));
            }
        };

        let idx_slot = self.new_local(&GoType::Int, rspan.clone())?;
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
        self.emit(InstructionV2::LoadLocal(len_slot));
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
            if is_map {
                let ks_ir = self.env.intern_ir(&GoType::Slice(Box::new(key_ty.clone())));
                self.emit(InstructionV2::LoadLocal(keys_slot.unwrap()));
                self.emit(InstructionV2::LoadLocal(idx_slot));
                self.emit(InstructionV2::SliceGetAt {
                    slice_ty: ks_ir,
                    source: self.span(&ktok.span),
                });
            } else {
                self.emit(InstructionV2::LoadLocal(idx_slot));
            }
            if is_short {
                self.store_new_local_from_stack(ktok, key_ty.clone())?;
            } else {
                let loc = self.lookup_local(ktok)?;
                self.store_existing_local_from_stack(&loc, &ktok.span)?;
            }
        }
        if let Some(Some(vtok)) = val_var {
            let vs_ty = GoType::Slice(Box::new(slice_elem_ty.unwrap_or_else(|| val_ty.clone())));
            let vs_ir = self.env.intern_ir(&vs_ty);
            self.emit(InstructionV2::LoadLocal(vals_slot.unwrap()));
            self.emit(InstructionV2::LoadLocal(idx_slot));
            self.emit(InstructionV2::SliceGetAt {
                slice_ty: vs_ir,
                source: self.span(&vtok.span),
            });
            if is_short {
                self.store_new_local_from_stack(vtok, val_ty)?;
            } else {
                let loc = self.lookup_local(vtok)?;
                self.store_existing_local_from_stack(&loc, &vtok.span)?;
            }
        }

        self.parse_block_contents()?;
        self.scopes.pop();
        self.local_consts.pop();
        self.jump_to(post_blk);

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
        Ok(false)
    }
}

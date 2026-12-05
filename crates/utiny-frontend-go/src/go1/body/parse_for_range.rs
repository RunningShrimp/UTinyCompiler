use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    pub(super) fn parse_for_range(&mut self) -> Go1Result<bool> {
        self.scopes.push(BTreeMap::new());
        self.local_consts.push(BTreeMap::new());
        let mut key_var: Option<Option<&'a Token<'a>>> = None;
        let mut val_var: Option<Option<&'a Token<'a>>> = None;
        let mut is_short = false;
        if !self.cursor.consume("range") {
            let k = if self.cursor.consume("_") {
                None
            } else {
                Some(self.cursor.expect_identifier()?)
            };
            key_var = Some(k);
            if self.cursor.consume(",") {
                let v = if self.cursor.consume("_") {
                    None
                } else {
                    Some(self.cursor.expect_identifier()?)
                };
                val_var = Some(v);
            }
            is_short = self.cursor.consume(":=");
            if !is_short {
                self.cursor.expect("=")?;
            }
            self.cursor.expect("range")?;
        }
        let coll = self.parse_expr(1)?;
        let coll_ty = coll.concrete_ty();
        let under = self.env.underlying(&coll_ty).clone();
        let rspan = coll.span.clone();
        let i64_id = self.env.table.i64_id();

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
            self.emit_expr(&coll, &coll_ty)?;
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

        // Go 1.22: `for i := range N` / `for range N` (range over integer)
        if under.is_integer() {
            let n_slot = self.new_local(&GoType::Int, rspan.clone())?;
            let idx_slot = self.new_local(&GoType::Int, rspan.clone())?;
            self.emit_expr(&coll, &coll_ty)?;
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

        // Go Core: `for idx, r := range str` (UTF-8 rune iteration with exact byte indices)
        if under == GoType::String {
            let s_slot = self.new_local(&GoType::String, rspan.clone())?;
            let len_slot = self.new_local(&GoType::Int, rspan.clone())?;
            let idx_slot = self.new_local(&GoType::Int, rspan.clone())?;
            let rune_slot = self.new_local(&GoType::Int32, rspan.clone())?;
            let width_slot = self.new_local(&GoType::Int, rspan.clone())?;
            self.emit_expr(&coll, &coll_ty)?;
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

            // Decode UTF-8 sequence at s[idx] into (rune_slot: i32, width_slot: i64)
            self.current_block = decode_blk;
            let u8_id = self.env.table.u8_id();
            let i32_id = self.env.table.i32_id();
            let b0_slot = self.new_local(&GoType::Int32, rspan.clone())?;
            let src_sp = self.span(&rspan);
            self.emit(InstructionV2::LoadLocal(s_slot));
            self.emit(InstructionV2::LoadLocal(idx_slot));
            self.emit(InstructionV2::StringIndexAt {
                source: src_sp.clone(),
            });
            self.emit(InstructionV2::CastAt {
                from: u8_id,
                to: i32_id,
                mode: CastMode::IntToInt,
                source: src_sp.clone(),
            });
            self.emit(InstructionV2::StoreLocal(b0_slot));

            // Check 1-byte ASCII: b0 < 0x80
            let ascii_blk = self.current_block.map(|_| self.new_block());
            let non_ascii_blk = self.current_block.map(|_| self.new_block());
            self.emit(InstructionV2::LoadLocal(b0_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0x80,
            });
            self.emit(InstructionV2::CompareAt {
                ty: i32_id,
                op: CompareOpV2::Lt,
                source: src_sp.clone(),
            });
            if let (Some(a), Some(na)) = (ascii_blk, non_ascii_blk) {
                self.end_block(TerminatorV2::Branch {
                    if_true: a,
                    if_false: na,
                });
            }
            self.current_block = ascii_blk;
            self.emit(InstructionV2::LoadLocal(b0_slot));
            self.emit(InstructionV2::StoreLocal(rune_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: 1,
            });
            self.emit(InstructionV2::StoreLocal(width_slot));
            self.jump_to(body_blk);

            // Multi-byte UTF-8: check 2-byte `(b0 & 0xE0) == 0xC0`, 3-byte `(b0 & 0xF0) == 0xE0`, 4-byte `(b0 & 0xF8) == 0xF0`
            self.current_block = non_ascii_blk;
            let two_blk = self.current_block.map(|_| self.new_block());
            let not_two_blk = self.current_block.map(|_| self.new_block());
            self.emit(InstructionV2::LoadLocal(b0_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0xE0,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i32_id,
                op: IntOp::BitAnd,
                overflow: OverflowMode::Wrapping,
                source: src_sp.clone(),
            });
            self.emit(InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0xC0,
            });
            self.emit(InstructionV2::CompareAt {
                ty: i32_id,
                op: CompareOpV2::Eq,
                source: src_sp.clone(),
            });
            if let (Some(t2), Some(nt2)) = (two_blk, not_two_blk) {
                self.end_block(TerminatorV2::Branch {
                    if_true: t2,
                    if_false: nt2,
                });
            }
            // 2-byte: ((b0 & 0x1F) << 6) | (s[idx+1] & 0x3F)
            self.current_block = two_blk;
            self.emit(InstructionV2::LoadLocal(b0_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0x1F,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i32_id,
                op: IntOp::BitAnd,
                overflow: OverflowMode::Wrapping,
                source: src_sp.clone(),
            });
            self.emit(InstructionV2::ConstInt {
                ty: i32_id,
                bits: 6,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i32_id,
                op: IntOp::Shl,
                overflow: OverflowMode::Wrapping,
                source: src_sp.clone(),
            });
            self.emit(InstructionV2::LoadLocal(s_slot));
            self.emit(InstructionV2::LoadLocal(idx_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: 1,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i64_id,
                op: IntOp::Add,
                overflow: OverflowMode::Wrapping,
                source: src_sp.clone(),
            });
            self.emit(InstructionV2::StringIndexAt {
                source: src_sp.clone(),
            });
            self.emit(InstructionV2::CastAt {
                from: u8_id,
                to: i32_id,
                mode: CastMode::IntToInt,
                source: src_sp.clone(),
            });
            self.emit(InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0x3F,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i32_id,
                op: IntOp::BitAnd,
                overflow: OverflowMode::Wrapping,
                source: src_sp.clone(),
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i32_id,
                op: IntOp::BitOr,
                overflow: OverflowMode::Wrapping,
                source: src_sp.clone(),
            });
            self.emit(InstructionV2::StoreLocal(rune_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: 2,
            });
            self.emit(InstructionV2::StoreLocal(width_slot));
            self.jump_to(body_blk);

            // 3-byte or 4-byte / invalid fallback
            self.current_block = not_two_blk;
            let three_blk = self.current_block.map(|_| self.new_block());
            let four_or_inv_blk = self.current_block.map(|_| self.new_block());
            self.emit(InstructionV2::LoadLocal(b0_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0xF0,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i32_id,
                op: IntOp::BitAnd,
                overflow: OverflowMode::Wrapping,
                source: src_sp.clone(),
            });
            self.emit(InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0xE0,
            });
            self.emit(InstructionV2::CompareAt {
                ty: i32_id,
                op: CompareOpV2::Eq,
                source: src_sp.clone(),
            });
            if let (Some(t3), Some(f4)) = (three_blk, four_or_inv_blk) {
                self.end_block(TerminatorV2::Branch {
                    if_true: t3,
                    if_false: f4,
                });
            }
            self.current_block = three_blk;
            // ((b0 & 0x0F) << 12) | ((b1 & 0x3F) << 6) | (b2 & 0x3F)
            self.emit(InstructionV2::LoadLocal(b0_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0x0F,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i32_id,
                op: IntOp::BitAnd,
                overflow: OverflowMode::Wrapping,
                source: src_sp.clone(),
            });
            self.emit(InstructionV2::ConstInt {
                ty: i32_id,
                bits: 12,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i32_id,
                op: IntOp::Shl,
                overflow: OverflowMode::Wrapping,
                source: src_sp.clone(),
            });
            for (byte_off, shift) in [(1u64, 6u64), (2u64, 0u64)] {
                self.emit(InstructionV2::LoadLocal(s_slot));
                self.emit(InstructionV2::LoadLocal(idx_slot));
                self.emit(InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: byte_off,
                });
                self.emit(InstructionV2::IntOpAt {
                    ty: i64_id,
                    op: IntOp::Add,
                    overflow: OverflowMode::Wrapping,
                    source: src_sp.clone(),
                });
                self.emit(InstructionV2::StringIndexAt {
                    source: src_sp.clone(),
                });
                self.emit(InstructionV2::CastAt {
                    from: u8_id,
                    to: i32_id,
                    mode: CastMode::IntToInt,
                    source: src_sp.clone(),
                });
                self.emit(InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: 0x3F,
                });
                self.emit(InstructionV2::IntOpAt {
                    ty: i32_id,
                    op: IntOp::BitAnd,
                    overflow: OverflowMode::Wrapping,
                    source: src_sp.clone(),
                });
                if shift > 0 {
                    self.emit(InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: shift,
                    });
                    self.emit(InstructionV2::IntOpAt {
                        ty: i32_id,
                        op: IntOp::Shl,
                        overflow: OverflowMode::Wrapping,
                        source: src_sp.clone(),
                    });
                }
                self.emit(InstructionV2::IntOpAt {
                    ty: i32_id,
                    op: IntOp::BitOr,
                    overflow: OverflowMode::Wrapping,
                    source: src_sp.clone(),
                });
            }
            self.emit(InstructionV2::StoreLocal(rune_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: 3,
            });
            self.emit(InstructionV2::StoreLocal(width_slot));
            self.jump_to(body_blk);

            self.current_block = four_or_inv_blk;
            // 4-byte: ((b0 & 0x07) << 18) | ((b1 & 0x3F) << 12) | ((b2 & 0x3F) << 6) | (b3 & 0x3F)
            self.emit(InstructionV2::LoadLocal(b0_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i32_id,
                bits: 0x07,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i32_id,
                op: IntOp::BitAnd,
                overflow: OverflowMode::Wrapping,
                source: src_sp.clone(),
            });
            self.emit(InstructionV2::ConstInt {
                ty: i32_id,
                bits: 18,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i32_id,
                op: IntOp::Shl,
                overflow: OverflowMode::Wrapping,
                source: src_sp.clone(),
            });
            for (byte_off, shift) in [(1u64, 12u64), (2u64, 6u64), (3u64, 0u64)] {
                self.emit(InstructionV2::LoadLocal(s_slot));
                self.emit(InstructionV2::LoadLocal(idx_slot));
                self.emit(InstructionV2::ConstInt {
                    ty: i64_id,
                    bits: byte_off,
                });
                self.emit(InstructionV2::IntOpAt {
                    ty: i64_id,
                    op: IntOp::Add,
                    overflow: OverflowMode::Wrapping,
                    source: src_sp.clone(),
                });
                self.emit(InstructionV2::StringIndexAt {
                    source: src_sp.clone(),
                });
                self.emit(InstructionV2::CastAt {
                    from: u8_id,
                    to: i32_id,
                    mode: CastMode::IntToInt,
                    source: src_sp.clone(),
                });
                self.emit(InstructionV2::ConstInt {
                    ty: i32_id,
                    bits: 0x3F,
                });
                self.emit(InstructionV2::IntOpAt {
                    ty: i32_id,
                    op: IntOp::BitAnd,
                    overflow: OverflowMode::Wrapping,
                    source: src_sp.clone(),
                });
                if shift > 0 {
                    self.emit(InstructionV2::ConstInt {
                        ty: i32_id,
                        bits: shift,
                    });
                    self.emit(InstructionV2::IntOpAt {
                        ty: i32_id,
                        op: IntOp::Shl,
                        overflow: OverflowMode::Wrapping,
                        source: src_sp.clone(),
                    });
                }
                self.emit(InstructionV2::IntOpAt {
                    ty: i32_id,
                    op: IntOp::BitOr,
                    overflow: OverflowMode::Wrapping,
                    source: src_sp.clone(),
                });
            }
            self.emit(InstructionV2::StoreLocal(rune_slot));
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: 4,
            });
            self.emit(InstructionV2::StoreLocal(width_slot));
            self.jump_to(body_blk);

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

        // Go 1.23: Range-over-function iterators (`iter.Seq[V]` / `iter.Seq2[K, V]` / `func(func(...) bool)`)
        if let GoType::Func {
            params: ref seq_params,
            results: ref seq_results,
        } = under
        {
            if seq_params.len() == 1 && seq_results.is_empty() {
                if let GoType::Func {
                    params: yield_params,
                    results: yield_results,
                } = self.env.underlying(&seq_params[0]).clone()
                {
                    if yield_results == vec![GoType::Bool] && yield_params.len() <= 2 {
                        let yield_func_ty = seq_params[0].clone();
                        let yield_func_ir = self.env.intern_ir(&yield_func_ty);
                        // Capture loop body tokens `{ ... }`
                        let remaining = self.cursor.tokens.as_slice();
                        self.cursor.expect("{")?;
                        let mut depth = 1_usize;
                        while depth != 0 {
                            let t = self
                                .cursor
                                .tokens
                                .next()
                                .ok_or_else(|| self.cursor.error("expected '}'"))?;
                            match t.text {
                                "{" => depth += 1,
                                "}" => depth -= 1,
                                _ => {}
                            }
                        }
                        let body_tokens = &remaining[..remaining.len() - self.cursor.tokens.len()];

                        // Determine outer captured locals referenced in body_tokens
                        let mut referenced: BTreeSet<&str> = BTreeSet::new();
                        for t in body_tokens {
                            if is_identifier(t.text) {
                                referenced.insert(t.text);
                            }
                        }
                        let mut captured: Vec<(String, Local)> = Vec::new();
                        let mut seen_cap: BTreeSet<String> = BTreeSet::new();
                        let bound_k = key_var.flatten().map(|t| t.text);
                        let bound_v = val_var.flatten().map(|t| t.text);
                        for scope in self.scopes.iter().rev() {
                            for (name, loc) in scope {
                                if referenced.contains(name.as_str())
                                    && bound_k != Some(name.as_str())
                                    && bound_v != Some(name.as_str())
                                    && !seen_cap.contains(name)
                                {
                                    seen_cap.insert(name.clone());
                                    captured.push((name.clone(), loc.clone()));
                                }
                            }
                        }
                        captured.sort_by(|a, b| a.0.cmp(&b.0));

                        type YieldEnvInfo = Option<(TypeId, GoType, Vec<(String, Local)>)>;
                        let env_info: YieldEnvInfo = if captured.is_empty() {
                            None
                        } else {
                            let env_name = format!("__yield_env_{}", self.env.structs.len());
                            let mut fields = Vec::with_capacity(captured.len());
                            let mut ir_fields = Vec::with_capacity(captured.len());
                            let mut offset = 0u64;
                            for (idx, (cname, loc)) in captured.iter().enumerate() {
                                let cptr_ty = GoType::Pointer(Box::new(loc.ty.clone()));
                                let cptr_ir = self.env.intern_ir(&cptr_ty);
                                fields.push(GoStructField {
                                    name: format!("c{idx}_{cname}"),
                                    ty: cptr_ty,
                                    embedded: false,
                                    byte_offset: offset,
                                });
                                ir_fields.push(StructFieldDef {
                                    name: format!("c{idx}_{cname}"),
                                    ty: cptr_ir,
                                    byte_offset: offset,
                                    bitfield: None,
                                    embedded: false,
                                });
                                offset += 8;
                            }
                            let def_digest = digest_bytes(
                                format!("go1.yenv:{env_name}:{ir_fields:?}").as_bytes(),
                            );
                            let env_ir = self.env.table.intern(TypeKind::Struct {
                                nominal_id: NominalId {
                                    profile: GO1_PROFILE.to_owned(),
                                    file: self.cursor.file.to_owned(),
                                    name: env_name.clone(),
                                    def_digest: def_digest.clone(),
                                },
                                fields: ir_fields,
                                size: offset,
                                align: 8,
                                has_flex_array: false,
                            });
                            let sid = self.env.structs.len();
                            self.env.structs.push(GoStructDef {
                                name: env_name,
                                file: self.cursor.file.to_owned(),
                                span: rspan.clone(),
                                fields,
                                size: offset,
                                align: 8,
                                ir_id: env_ir,
                                def_digest,
                            });
                            let env_ptr_ty = GoType::Pointer(Box::new(GoType::Struct(sid)));
                            let env_ptr_ir = self.env.intern_ir(&env_ptr_ty);
                            Some((env_ptr_ir, env_ptr_ty, captured))
                        };

                        let (child_escaped, child_captured) =
                            collect_escaped_names(body_tokens, self.env);
                        let end_pos = body_tokens.last().map_or(rspan.end, |t| t.span.end);
                        let child_results = vec![GoType::Bool];
                        let has_env = env_info.is_some();
                        let mut child = FnLowerer {
                            cursor: Cursor::new(body_tokens, self.cursor.file, end_pos),
                            definitions: self.definitions,
                            indices: self.indices,
                            pkg_consts: self.pkg_consts,
                            templates: self.templates,
                            env: self.env,
                            results: &child_results,
                            function: self.function,
                            facts: None,
                            emit_ir: self.emit_ir,
                            escaped: child_escaped,
                            captured_in_closure: child_captured,
                            scopes: vec![BTreeMap::new()],
                            local_consts: self.local_consts.clone(),
                            loops: Vec::new(),
                            blocks: Vec::new(),
                            current_block: None,
                            next_slot: (if has_env { 1 } else { 0 }) + yield_params.len(),
                            next_select_site: 0,
                            iota: self.iota,
                            named_results: Vec::new(),
                            bag: None,
                            recovery_steps: 0,
                            expr_depth: 0,
                            block_depth: 0,
                            has_defer: false,
                            recover_block: None,
                            in_yield_range: true,
                            pending_label: None,
                        };
                        if child.emit_ir {
                            child.current_block = Some(child.new_block());
                        }
                        if let Some((env_ptr_ir, _, ref caps)) = env_info {
                            for (idx, (cname, outer_loc)) in caps.iter().enumerate() {
                                let cptr_ty = GoType::Pointer(Box::new(outer_loc.ty.clone()));
                                let _cptr_ir = child.env.intern_ir(&cptr_ty);
                                let ptr_to_cptr =
                                    child.env.intern_ir(&GoType::Pointer(Box::new(cptr_ty)));
                                let local_cell_slot = child.new_local(
                                    &GoType::Pointer(Box::new(outer_loc.ty.clone())),
                                    outer_loc.declaration.clone(),
                                )?;
                                child.emit(InstructionV2::LoadLocal(0));
                                child.emit(InstructionV2::FieldPtr {
                                    ptr_ty: env_ptr_ir,
                                    field_idx: idx,
                                    out_ptr_ty: ptr_to_cptr,
                                });
                                child.emit(InstructionV2::LoadPtrAt {
                                    ptr_ty: ptr_to_cptr,
                                    volatile: false,
                                    atomic: false,
                                    source: child.span(&outer_loc.declaration),
                                });
                                child.emit(InstructionV2::StoreLocal(local_cell_slot));
                                child.scopes[0].insert(
                                    cname.clone(),
                                    Local::param(
                                        local_cell_slot,
                                        outer_loc.ty.clone(),
                                        true,
                                        outer_loc.declaration.clone(),
                                    ),
                                );
                            }
                        }
                        let param_base = if has_env { 1 } else { 0 };
                        if let Some(Some(ktok)) = key_var {
                            if let Some(kty) = yield_params.first() {
                                child.scopes[0].insert(
                                    ktok.text.to_owned(),
                                    Local::param(param_base, kty.clone(), false, ktok.span.clone()),
                                );
                            }
                        }
                        if let Some(Some(vtok)) = val_var {
                            if let Some(vty) = yield_params.get(1) {
                                child.scopes[0].insert(
                                    vtok.text.to_owned(),
                                    Local::param(
                                        param_base + 1,
                                        vty.clone(),
                                        false,
                                        vtok.span.clone(),
                                    ),
                                );
                            }
                        }
                        child.parse_block_contents()?;
                        if child.current_block.is_some() {
                            child.emit(InstructionV2::ConstBool(true));
                            child.end_block(TerminatorV2::Return { count: 1 });
                        }
                        let mut fn_params = Vec::new();
                        if let Some((env_ptr_ir, _, _)) = &env_info {
                            fn_params.push(*env_ptr_ir);
                        }
                        for pty in &yield_params {
                            fn_params.push(child.env.intern_ir(pty));
                        }
                        let bool_ir = child.env.table.bool_id();
                        let child_blocks = child.blocks;
                        let yield_fn_name =
                            format!("__yield_closure_{}", self.env.extra_functions.len());
                        let yield_fn_idx = if self.emit_ir {
                            self.env.alloc_extra_fn(FunctionIrV2 {
                                name: yield_fn_name,
                                params: fn_params,
                                results: vec![bool_ir],
                                entry: 0,
                                blocks: child_blocks,
                            })
                        } else {
                            0
                        };

                        // Emit `seq(yield_closure)` in outer function
                        self.emit_expr(&coll, &coll_ty)?;
                        self.emit_unwrap_to_underlying(&coll_ty);
                        let env_ptr_ir_opt = if let Some((env_ptr_ir, env_ptr_ty, caps)) = env_info
                        {
                            let GoType::Pointer(ref inner_struct) = env_ptr_ty else {
                                unreachable!()
                            };
                            let env_struct_ir = self.env.intern_ir(inner_struct);
                            let env_slot = self.new_local(&env_ptr_ty, rspan.clone())?;
                            let sp = self.span(&rspan);
                            self.emit(InstructionV2::HeapAllocAt {
                                ptr_ty: env_ptr_ir,
                                count_on_stack: false,
                                source: sp.clone(),
                            });
                            self.emit(InstructionV2::StoreLocal(env_slot));
                            self.emit(InstructionV2::LoadLocal(env_slot));
                            for (_, outer_loc) in &caps {
                                self.emit(InstructionV2::LoadLocal(outer_loc.slot));
                            }
                            self.emit(InstructionV2::MakeStruct { ty: env_struct_ir });
                            self.emit(InstructionV2::StorePtrAt {
                                ptr_ty: env_ptr_ir,
                                volatile: false,
                                atomic: false,
                                source: sp,
                            });
                            self.emit(InstructionV2::LoadLocal(env_slot));
                            Some(env_ptr_ir)
                        } else {
                            None
                        };
                        self.emit(InstructionV2::MakeClosure {
                            func_ty: yield_func_ir,
                            function: yield_fn_idx,
                            env_ptr_ty: env_ptr_ir_opt,
                        });
                        let seq_ir = self.env.intern_ir(&under);
                        self.emit(InstructionV2::CallIndirectAt {
                            func_ty: seq_ir,
                            source: self.span(&rspan),
                        });
                        self.scopes.pop();
                        self.local_consts.pop();
                        return Ok(false);
                    }
                }
            }
        }

        // Go Core: Fixed array `[N]T` or pointer to fixed array `*[N]T`
        let array_range_info = match &under {
            GoType::Array(ety, len) => Some(((**ety).clone(), *len, false)),
            GoType::Pointer(inner) => match self.env.underlying(inner) {
                GoType::Array(ety, len) => Some(((**ety).clone(), *len, true)),
                _ => None,
            },
            _ => None,
        };
        if let Some((elem_ty, arr_len, is_ptr_arr)) = array_range_info {
            let arr_ty = GoType::Array(Box::new(elem_ty.clone()), arr_len);
            let arr_ir = self.env.intern_ir(&arr_ty);
            let arr_slot = self.new_local(&arr_ty, rspan.clone())?;
            let idx_slot = self.new_local(&GoType::Int, rspan.clone())?;
            self.emit_expr(&coll, &coll_ty)?;
            self.emit_unwrap_to_underlying(&coll_ty);
            if is_ptr_arr {
                let ptr_ir = self.env.intern_ir(&under);
                self.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(&rspan),
                });
            }
            self.emit(InstructionV2::StoreLocal(arr_slot));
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
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: arr_len,
            });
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
                if is_short {
                    self.store_new_local_from_stack(ktok, GoType::Int)?;
                } else {
                    let loc = self.lookup_local(ktok)?;
                    self.store_existing_local_from_stack(&loc, &ktok.span)?;
                }
            }
            if let Some(Some(vtok)) = val_var {
                self.emit(InstructionV2::LoadLocal(arr_slot));
                self.emit(InstructionV2::LoadLocal(idx_slot));
                self.emit(InstructionV2::IndexArrayAt {
                    ty: arr_ir,
                    source: self.span(&vtok.span),
                });
                if is_short {
                    self.store_new_local_from_stack(vtok, elem_ty)?;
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
                self.emit_expr(&coll, &coll_ty)?;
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
                self.emit_expr(&coll, &coll_ty)?;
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

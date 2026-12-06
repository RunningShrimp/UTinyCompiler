use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_utf8_decode(
        &mut self,
        decode_blk: Option<usize>,
        body_blk: Option<usize>,
        s_slot: usize,
        idx_slot: usize,
        rune_slot: usize,
        width_slot: usize,
        rspan: &std::ops::Range<usize>,
    ) -> Go1Result<()> {
        let i64_id = self.env.table.i64_id();
        // Decode UTF-8 sequence at s[idx] into (rune_slot: i32, width_slot: i64)
        self.current_block = decode_blk;
        let u8_id = self.env.table.u8_id();
        let i32_id = self.env.table.i32_id();
        let b0_slot = self.new_local(&GoType::Int32, rspan.clone())?;
        let src_sp = self.span(rspan);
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
        self.emit_utf8_two_byte(
            two_blk, body_blk, b0_slot, s_slot, idx_slot, rune_slot, width_slot, rspan,
        )?;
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
        self.emit_utf8_three_byte(
            three_blk, body_blk, b0_slot, s_slot, idx_slot, rune_slot, width_slot, rspan,
        )?;
        self.emit_utf8_four_byte(
            four_or_inv_blk,
            body_blk,
            b0_slot,
            s_slot,
            idx_slot,
            rune_slot,
            width_slot,
            rspan,
        )?;
        Ok(())
    }
}

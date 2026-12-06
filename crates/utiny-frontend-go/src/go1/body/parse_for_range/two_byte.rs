use super::*;

impl<'a> FnLowerer<'a, '_, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_utf8_two_byte(
        &mut self,
        block: Option<usize>,
        body_blk: Option<usize>,
        b0_slot: usize,
        s_slot: usize,
        idx_slot: usize,
        rune_slot: usize,
        width_slot: usize,
        rspan: &std::ops::Range<usize>,
    ) -> Go1Result<()> {
        let u8_id = self.env.table.u8_id();
        let i32_id = self.env.table.i32_id();
        let i64_id = self.env.table.i64_id();
        let src_sp = self.span(rspan);
        // 2-byte: ((b0 & 0x1F) << 6) | (s[idx+1] & 0x3F)
        self.current_block = block;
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
        Ok(())
    }
}

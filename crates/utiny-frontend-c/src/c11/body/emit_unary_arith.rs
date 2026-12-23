use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn emit_unary_arith(
        &mut self,
        ty: &C11Type,
        iop: IntOp,
        fop: FloatOp,
        cop: ComplexOp,
        span: &Range<usize>,
    ) {
        self.reject_int128_compute(ty, span);
        let ir_ty = self.env.intern_ir(ty);
        if ty.is_complex() {
            self.emit(InstructionV2::ComplexOpAt {
                ty: ir_ty,
                op: cop,
                source: self.span(span),
            });
        } else if ty.is_real_float() {
            self.emit(InstructionV2::FloatOpAt {
                ty: ir_ty,
                op: fop,
                source: self.span(span),
            });
        } else {
            let ovf = self.int_overflow(ty);
            self.emit(InstructionV2::IntOpAt {
                ty: ir_ty,
                op: iop,
                overflow: ovf,
                source: self.span(span),
            });
        }
    }

    pub(super) fn emit_bitint_mask(&mut self, bits: u8, signed: bool, span: &Range<usize>) {
        if bits >= 64 {
            return;
        }
        let src = self.span(span);
        if signed {
            let i64_id = self.env.table.i64_id();
            let shift = 64u64 - u64::from(bits);
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: shift,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i64_id,
                op: IntOp::Shl,
                overflow: OverflowMode::Wrapping,
                source: src.clone(),
            });
            self.emit(InstructionV2::ConstInt {
                ty: i64_id,
                bits: shift,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: i64_id,
                op: IntOp::Shr,
                overflow: OverflowMode::Wrapping,
                source: src,
            });
        } else {
            let u64_id = self.env.table.u64_id();
            let mask = (1u64 << bits) - 1;
            self.emit(InstructionV2::ConstInt {
                ty: u64_id,
                bits: mask,
            });
            self.emit(InstructionV2::IntOpAt {
                ty: u64_id,
                op: IntOp::BitAnd,
                overflow: OverflowMode::UnsignedWrap,
                source: src,
            });
        }
    }

    pub(super) fn int_overflow(&self, ty: &C11Type) -> OverflowMode {
        if matches!(ty, C11Type::BitInt { .. }) {
            return OverflowMode::Wrapping;
        }
        if ty.int_info(self.env).is_some_and(|(_, signed)| signed) {
            OverflowMode::Checked
        } else {
            OverflowMode::UnsignedWrap
        }
    }

    pub(super) fn lookup_local(&self, name: &str, span: &Range<usize>) -> C11Result<Local> {
        self.find_local(name).ok_or_else(|| {
            c11_error(
                self.file,
                span.clone(),
                "E-C11-DECLARATION",
                "type_check",
                format!("unknown local {name}"),
            )
        })
    }

    pub(super) fn find_local(&self, name: &str) -> Option<Local> {
        self.scopes.iter().rev().find_map(|s| s.get(name).cloned())
    }

    pub(super) fn alloc_slot(&mut self, ty: &C11Type, span: Range<usize>) -> C11Result<usize> {
        let ir_ty = self.env.intern_ir(ty);
        let binding = self.slot_alloc.alloc_temp(ir_ty, self.file, span)?;
        self.emit_slot_local(&binding, ir_ty, false);
        Ok(binding.slot)
    }

    pub(super) fn alloc_slot_at_entry(
        &mut self,
        ty: &C11Type,
        span: Range<usize>,
    ) -> C11Result<usize> {
        let ir_ty = self.env.intern_ir(ty);
        let binding = self.slot_alloc.alloc_temp(ir_ty, self.file, span)?;
        self.emit_slot_local(&binding, ir_ty, true);
        Ok(binding.slot)
    }

    pub(super) fn alloc_local_slot(
        &mut self,
        ty: &C11Type,
        span: Range<usize>,
    ) -> C11Result<usize> {
        let ir_ty = self.env.intern_ir(ty);
        let binding = self.slot_alloc.alloc_local(ir_ty, self.file, span)?;
        self.emit_slot_local(&binding, ir_ty, false);
        Ok(binding.slot)
    }

    pub(super) fn alloc_persistent_slot(
        &mut self,
        ty: &C11Type,
        span: Range<usize>,
    ) -> C11Result<usize> {
        let ir_ty = self.env.intern_ir(ty);
        let binding = self.slot_alloc.alloc_persistent(ir_ty, self.file, span)?;
        self.emit_slot_local(&binding, ir_ty, false);
        Ok(binding.slot)
    }

    fn emit_slot_local(
        &mut self,
        binding: &slot_alloc_fn::SlotBinding,
        ir_ty: utiny_ir::v2::types::TypeId,
        at_entry: bool,
    ) {
        if !binding.fresh || !self.emit_ir {
            return;
        }
        if !self.blocks.is_empty() && (at_entry || self.current.is_none()) {
            // Unreachable code (after return / dead arm) can still create
            // blocks later (e.g. a dead switch test reading this slot);
            // declare the slot in the entry block so the IR stays valid.
            self.blocks[0]
                .instructions
                .insert(0, InstructionV2::Local(binding.slot, ir_ty));
        } else {
            self.emit(InstructionV2::Local(binding.slot, ir_ty));
        }
    }

    pub(super) fn temp_slot_checkpoint(&self) -> usize {
        self.slot_alloc.active_temps_len()
    }

    pub(super) fn release_temp_slots(&mut self, mark: usize) {
        self.slot_alloc.release_temps_to(mark);
    }

    pub(super) fn span(&self, range: &Range<usize>) -> SourceSpan {
        SourceSpan {
            file: self.file.to_owned(),
            start: range.start,
            end: range.end,
        }
    }

    pub(super) fn new_block(&mut self) -> usize {
        let idx = self.blocks.len();
        self.blocks.push(BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Jump { target: idx },
        });
        idx
    }

    pub(super) fn new_reachable_block(&mut self) -> Option<usize> {
        self.current.map(|_| self.new_block())
    }

    pub(super) fn current_or_new(&mut self, hint: Option<usize>) -> Option<usize> {
        hint.map(|_| self.new_block())
    }

    pub(super) fn branch(&mut self) -> (Option<usize>, Option<usize>) {
        if self.current.is_none() {
            return (None, None);
        }
        let if_true = self.new_block();
        let if_false = self.new_block();
        self.end(TerminatorV2::Branch { if_true, if_false });
        (Some(if_true), Some(if_false))
    }

    pub(super) fn jump(&mut self, target: Option<usize>) {
        if let Some(target) = target {
            self.end(TerminatorV2::Jump { target });
        }
    }

    pub(super) fn end(&mut self, term: TerminatorV2) {
        if let Some(blk) = self.current.take() {
            self.blocks[blk].terminator = term;
        }
    }

    pub(super) fn emit(&mut self, inst: InstructionV2) {
        if self.emit_ir {
            if let Some(blk) = self.current {
                self.blocks[blk].instructions.push(inst);
            }
        }
    }
}

pub(super) fn binary_op(sym: &str) -> Option<(BinOp, u8)> {
    Some(match sym {
        "||" => (BinOp::Or, 1),
        "&&" => (BinOp::And, 2),
        "|" => (BinOp::BitOr, 3),
        "^" => (BinOp::BitXor, 4),
        "&" => (BinOp::BitAnd, 5),
        "==" => (BinOp::Eq, 6),
        "!=" => (BinOp::Ne, 6),
        "<" => (BinOp::Lt, 7),
        "<=" => (BinOp::Le, 7),
        ">" => (BinOp::Gt, 7),
        ">=" => (BinOp::Ge, 7),
        "<<" => (BinOp::Shl, 8),
        ">>" => (BinOp::Shr, 8),
        "+" => (BinOp::Add, 9),
        "-" => (BinOp::Sub, 9),
        "*" => (BinOp::Mul, 10),
        "/" => (BinOp::Div, 10),
        "%" => (BinOp::Rem, 10),
        _ => return None,
    })
}

pub(super) fn int_width_bounds(bits: u8, signed: bool) -> (i128, i128) {
    if signed {
        let half = 1_i128 << (bits - 1);
        (-half, half - 1)
    } else {
        (0, (1_i128 << bits) - 1)
    }
}

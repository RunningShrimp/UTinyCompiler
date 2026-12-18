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
        let slot = self.next_slot;
        utiny_frontend_spi::local_slot_limit(self.file, span, slot)?;
        self.next_slot += 1;
        let ir_ty = self.env.intern_ir(ty);
        self.emit(InstructionV2::Local(slot, ir_ty));
        Ok(slot)
    }

    pub(super) fn alloc_slot_at_entry(
        &mut self,
        ty: &C11Type,
        span: Range<usize>,
    ) -> C11Result<usize> {
        let slot = self.next_slot;
        utiny_frontend_spi::local_slot_limit(self.file, span, slot)?;
        self.next_slot += 1;
        let ir_ty = self.env.intern_ir(ty);
        if self.emit_ir && !self.blocks.is_empty() {
            self.blocks[0]
                .instructions
                .insert(0, InstructionV2::Local(slot, ir_ty));
        }
        Ok(slot)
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

pub(super) fn count_initializer_elements(tokens: &[Token], start_idx: usize) -> u64 {
    let mut i = start_idx;
    if !matches!(tokens.get(i), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "=") {
        return 0;
    }
    i += 1;
    // W5-R (C11 6.4.5p4 + 6.7.9p15): a bare string-literal RUN initializes
    // a `char` array of the merged decoded bytes + NUL; the r6 arm took
    // the first literal only (`char s[] = "ab" "cde"` got length 3).
    if let Some(Token {
        kind: TokenKind::StringLit(first),
        ..
    }) = tokens.get(i)
    {
        let mut total = first.len();
        i += 1;
        while let Some(Token {
            kind: TokenKind::StringLit(more),
            ..
        }) = tokens.get(i)
        {
            total += more.len();
            i += 1;
        }
        return (total + 1) as u64;
    }
    match tokens.get(i) {
        Some(Token {
            kind: TokenKind::Symbol(s),
            ..
        }) if s == "{" => {
            i += 1;
            let mut count = 0u64;
            let mut depth = 0usize;
            let mut has_item = false;
            while let Some(tok) = tokens.get(i) {
                match &tok.kind {
                    TokenKind::Symbol(s) if s == "{" || s == "(" || s == "[" => {
                        depth += 1;
                        has_item = true;
                    }
                    TokenKind::Symbol(s) if s == "}" => {
                        if depth == 0 {
                            if has_item {
                                count += 1;
                            }
                            break;
                        }
                        depth -= 1;
                    }
                    TokenKind::Symbol(s) if s == ")" || s == "]" => {
                        depth = depth.saturating_sub(1);
                    }
                    TokenKind::Symbol(s) if s == "," && depth == 0 => {
                        if has_item {
                            count += 1;
                            has_item = false;
                        }
                    }
                    _ => {
                        has_item = true;
                    }
                }
                i += 1;
            }
            count
        }
        _ => 0,
    }
}

pub(super) fn int_width_bounds(bits: u8, signed: bool) -> (i128, i128) {
    if signed {
        let half = 1_i128 << (bits - 1);
        (-half, half - 1)
    } else {
        (0, (1_i128 << bits) - 1)
    }
}

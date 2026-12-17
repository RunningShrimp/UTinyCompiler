//! Wrap/overflow detection emitters for the GNU checked-arithmetic builtins
//! (`__builtin_{add,sub,mul}_overflow`), mechanically split from
//! `lower_overflow_fn.rs` under the 300-line file-size ratchet: the unsigned
//! (ULong) and signed (LongLong) 64-bit-domain detect sequences plus the
//! small domain emit helpers they share with `lower_overflow_fn.rs`.
//!
//! Emitting style is unchanged: straight-line `IntOpAt`/`CompareAt`/
//! `CastAt` instructions where StoreLocal consumes and LoadLocal reloads,
//! so nothing leaks onto the operand stack.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Unsigned wrap/detect (domain ULong). add: `(r & mask) != r`, at 64
    /// bits `r < a`; sub: `b > a`; mul: `(a != 0) & ((r & mask) / (a + (a ==
    /// 0)) != b)` with the divisor normalized so the division is defined.
    pub(super) fn emit_unsigned_detect(
        &mut self,
        op: IntOp,
        w: u32,
        slot_a: usize,
        slot_b: usize,
        r: usize,
        span: &Range<usize>,
    ) -> C11Result<(usize, usize)> {
        let domain_ty = C11Type::ULong;
        let rt = self.emit_mask_w(&domain_ty, r, w, span)?;
        match op {
            IntOp::Add => {
                if w < 64 {
                    self.emit(InstructionV2::LoadLocal(rt));
                    self.emit(InstructionV2::LoadLocal(r));
                    self.emit_domain_cmp(&domain_ty, CompareOpV2::Ne, span);
                } else {
                    self.emit(InstructionV2::LoadLocal(r));
                    self.emit(InstructionV2::LoadLocal(slot_a));
                    self.emit_domain_cmp(&domain_ty, CompareOpV2::Lt, span);
                }
            }
            IntOp::Sub => {
                self.emit(InstructionV2::LoadLocal(slot_b));
                self.emit(InstructionV2::LoadLocal(slot_a));
                self.emit_domain_cmp(&domain_ty, CompareOpV2::Gt, span);
            }
            IntOp::Mul => {
                // d = a + (a == 0); q = rt / d; ov = (a != 0) & (q != b)
                self.emit(InstructionV2::LoadLocal(slot_a));
                self.emit_const_domain(&domain_ty, 0);
                self.emit_domain_cmp(&domain_ty, CompareOpV2::Eq, span);
                self.emit_bool_as_domain(&domain_ty, span);
                self.emit(InstructionV2::LoadLocal(slot_a));
                self.emit_domain_op(&domain_ty, IntOp::Add, span);
                let d = self.alloc_slot(&domain_ty, span.clone())?;
                self.emit(InstructionV2::StoreLocal(d));
                self.emit(InstructionV2::LoadLocal(rt));
                self.emit(InstructionV2::LoadLocal(d));
                self.emit_domain_op(&domain_ty, IntOp::Div, span);
                self.emit(InstructionV2::LoadLocal(slot_b));
                self.emit_domain_cmp(&domain_ty, CompareOpV2::Ne, span);
                self.emit_bool_as_domain(&domain_ty, span);
                self.emit(InstructionV2::LoadLocal(slot_a));
                self.emit_const_domain(&domain_ty, 0);
                self.emit_domain_cmp(&domain_ty, CompareOpV2::Ne, span);
                self.emit_bool_as_domain(&domain_ty, span);
                self.emit_domain_op(&domain_ty, IntOp::BitAnd, span);
                // The combined 0/1 sits in the domain; the flag slot is Bool.
                self.emit_domain_as_bool(&domain_ty, span);
            }
            _ => unreachable!("overflow builtin op"),
        }
        let ov = self.alloc_slot(&C11Type::Bool, span.clone())?;
        self.emit(InstructionV2::StoreLocal(ov));
        Ok((rt, ov))
    }

    /// Signed wrap/detect (domain LongLong). add/sub (any width) and mul
    /// (width < 64): the value sign-extended back from `w` bits differs
    /// from the 64-bit intermediate; mul at 64 bits uses the normalized
    /// quotient test with the INT_MIN/-1 special case.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_signed_detect(
        &mut self,
        op: IntOp,
        w: u32,
        domain_ty: &C11Type,
        slot_a: usize,
        slot_b: usize,
        r: usize,
        span: &Range<usize>,
    ) -> C11Result<(usize, usize)> {
        if op == IntOp::Mul && w == 64 {
            return self.emit_signed_mul64_detect(domain_ty, slot_a, slot_b, r, span);
        }
        let rt = self.emit_mask_w(domain_ty, r, w, span)?;
        if w < 64 {
            // sext: ((rt & mask) << (64 - w)) >> (64 - w) (arithmetic shift)
            let sh = u64::from(64 - w);
            self.emit(InstructionV2::LoadLocal(rt));
            self.emit_const_domain(domain_ty, sh);
            self.emit_domain_op(domain_ty, IntOp::Shl, span);
            self.emit_const_domain(domain_ty, sh);
            self.emit_domain_op(domain_ty, IntOp::Shr, span);
            let sext = self.alloc_slot(domain_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(sext));
            self.emit(InstructionV2::LoadLocal(sext));
        } else {
            self.emit(InstructionV2::LoadLocal(rt));
        }
        self.emit(InstructionV2::LoadLocal(r));
        self.emit_domain_cmp(domain_ty, CompareOpV2::Ne, span);
        let ov = self.alloc_slot(&C11Type::Bool, span.clone())?;
        self.emit(InstructionV2::StoreLocal(ov));
        Ok((rt, ov))
    }

    /// 64-bit signed multiplication: `ov = (a != 0) & (b != 0) &
    /// (((a == MIN) & (b == -1)) | ((b == MIN) & (a == -1)) | r / (b + (b
    /// == 0)) != a)`; every division stays defined via the normalized
    /// divisor.
    fn emit_signed_mul64_detect(
        &mut self,
        domain_ty: &C11Type,
        slot_a: usize,
        slot_b: usize,
        r: usize,
        span: &Range<usize>,
    ) -> C11Result<(usize, usize)> {
        // d = b + (b == 0); q = r / d; div_case: q != a
        self.emit(InstructionV2::LoadLocal(slot_b));
        self.emit_const_domain(domain_ty, 0);
        self.emit_domain_cmp(domain_ty, CompareOpV2::Eq, span);
        self.emit_bool_as_domain(domain_ty, span);
        self.emit(InstructionV2::LoadLocal(slot_b));
        self.emit_domain_op(domain_ty, IntOp::Add, span);
        let d = self.alloc_slot(domain_ty, span.clone())?;
        self.emit(InstructionV2::StoreLocal(d));
        self.emit(InstructionV2::LoadLocal(r));
        self.emit(InstructionV2::LoadLocal(d));
        self.emit_domain_op(domain_ty, IntOp::Div, span);
        let q = self.alloc_slot(domain_ty, span.clone())?;
        self.emit(InstructionV2::StoreLocal(q));
        self.emit(InstructionV2::LoadLocal(q));
        self.emit(InstructionV2::LoadLocal(slot_a));
        self.emit_domain_cmp(domain_ty, CompareOpV2::Ne, span);
        self.emit_bool_as_domain(domain_ty, span);
        // min_case: (a == MIN & b == -1) | (b == MIN & a == -1)
        for (this, other) in [(slot_a, slot_b), (slot_b, slot_a)] {
            self.emit(InstructionV2::LoadLocal(this));
            self.emit_const_domain(domain_ty, u64::MIN);
            self.emit_domain_cmp(domain_ty, CompareOpV2::Eq, span);
            self.emit_bool_as_domain(domain_ty, span);
            self.emit(InstructionV2::LoadLocal(other));
            self.emit_const_domain(domain_ty, u64::MAX);
            self.emit_domain_cmp(domain_ty, CompareOpV2::Eq, span);
            self.emit_bool_as_domain(domain_ty, span);
            self.emit_domain_op(domain_ty, IntOp::BitAnd, span);
            self.emit_domain_op(domain_ty, IntOp::BitOr, span);
        }
        // no_zero: (a != 0) & (b != 0)
        for slot in [slot_a, slot_b] {
            self.emit(InstructionV2::LoadLocal(slot));
            self.emit_const_domain(domain_ty, 0);
            self.emit_domain_cmp(domain_ty, CompareOpV2::Ne, span);
            self.emit_bool_as_domain(domain_ty, span);
        }
        self.emit_domain_op(domain_ty, IntOp::BitAnd, span);
        self.emit_domain_op(domain_ty, IntOp::BitAnd, span);
        self.emit_domain_as_bool(domain_ty, span);
        let ov = self.alloc_slot(&C11Type::Bool, span.clone())?;
        self.emit(InstructionV2::StoreLocal(ov));
        Ok((r, ov))
    }

    pub(super) fn emit_const_domain(&mut self, domain_ty: &C11Type, bits: u64) {
        let ty = self.env.intern_ir(domain_ty);
        self.emit(InstructionV2::ConstInt { ty, bits });
    }

    pub(super) fn emit_domain_op(&mut self, domain_ty: &C11Type, op: IntOp, span: &Range<usize>) {
        let ty = self.env.intern_ir(domain_ty);
        self.emit(InstructionV2::IntOpAt {
            ty,
            op,
            overflow: OverflowMode::Wrapping,
            source: self.span(span),
        });
    }

    /// Compare the top two domain values, converting the flag to the domain
    /// (0/1) so further bitwise combination stays type-correct.
    fn emit_domain_cmp(&mut self, domain_ty: &C11Type, op: CompareOpV2, span: &Range<usize>) {
        let ty = self.env.intern_ir(domain_ty);
        self.emit(InstructionV2::CompareAt {
            ty,
            op,
            source: self.span(span),
        });
    }

    /// `bool -> domain (0/1)` for bitwise flag combination.
    fn emit_bool_as_domain(&mut self, domain_ty: &C11Type, span: &Range<usize>) {
        let bool_ir = self.env.intern_ir(&C11Type::Bool);
        let domain_ir = self.env.intern_ir(domain_ty);
        self.emit(InstructionV2::CastAt {
            from: bool_ir,
            to: domain_ir,
            mode: CastMode::BoolToInt,
            source: self.span(span),
        });
    }

    /// `domain (0/1) -> bool` for the flag slot (scalar truthiness).
    fn emit_domain_as_bool(&mut self, domain_ty: &C11Type, span: &Range<usize>) {
        let bool_ir = self.env.intern_ir(&C11Type::Bool);
        let domain_ir = self.env.intern_ir(domain_ty);
        self.emit(InstructionV2::CastAt {
            from: domain_ir,
            to: bool_ir,
            mode: CastMode::ScalarToBool,
            source: self.span(span),
        });
    }
}

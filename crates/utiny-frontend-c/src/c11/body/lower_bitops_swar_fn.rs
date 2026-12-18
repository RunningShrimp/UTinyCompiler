//! SWAR term emission for the runtime bit-count builtins (K-11, 2026-12-18):
//! the branch-free `IntOpAt` sequences behind every `emit_bit_*` helper used
//! by `body/lower_bitops_fn.rs`. The operand is evaluated once by the caller
//! and normalized to the unsigned 64-bit domain (masked to the builtin width
//! for the 32-bit forms); every helper here pushes its result on the current
//! block's operand stack in that same domain. Formulas (W = 32|64): popcount
//! is the standard SWAR reduction with final `(x*K) >> (W-8)` (plus `& 0xFF`
//! at W=32 to cut the multiply's garbage above bit 32); clz smears
//! `x |= x>>{1,2,4,...}` then computes `W - popcount(x)`; ctz =
//! `popcount((low - 1) & mask)` with `low = x & (0-x)`; ffs gates that plus
//! one by the nonzero factor `(x | (0-x)) >> (W-1)` so `ffs(0) == 0` holds;
//! parity = `popcount(x) & 1`; clrsb = `clz((x ^ sign_fill) & mask) - 1`;
//! abs = `(x + sign_fill) ^ sign_fill`, where `sign_fill = 0 - (x >> 63)`
//! is all-ones iff the sign-extended operand is negative (`Shr` at ULong is
//! logical, so `x >> 63` is the sign BIT, negated into the fill). C UB:
//! `clz(0)`/`ctz(0)` deterministically yield W. Values pinned against
//! `clang -std=gnu11 -O0` (tests/c_builtin_bitops_runtime.rs).

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Pushes popcount(slot): the standard SWAR reduction; `slot` is
    /// overwritten and must hold a value masked to `bits`.
    pub(super) fn emit_bit_popcount(
        &mut self,
        x: usize,
        bits: u32,
        span: &Range<usize>,
    ) -> C11Result<()> {
        let m1: u64 = if bits == 32 {
            0x5555_5555
        } else {
            0x5555_5555_5555_5555
        };
        let m3: u64 = if bits == 32 {
            0x3333_3333
        } else {
            0x3333_3333_3333_3333
        };
        let m4: u64 = if bits == 32 {
            0x0f0f_0f0f
        } else {
            0x0f0f_0f0f_0f0f_0f0f
        };
        let k: u64 = if bits == 32 {
            0x0101_0101
        } else {
            0x0101_0101_0101_0101
        };
        // x -= (x >> 1) & M1
        self.emit(InstructionV2::LoadLocal(x));
        self.emit(InstructionV2::LoadLocal(x));
        self.emit_bit_const_u64(1);
        self.emit_bit_u64_op(IntOp::Shr, span);
        self.emit_bit_const_u64(m1);
        self.emit_bit_u64_op(IntOp::BitAnd, span);
        self.emit_bit_u64_op(IntOp::Sub, span);
        self.emit(InstructionV2::StoreLocal(x));
        // x = (x & M3) + ((x >> 2) & M3)
        self.emit(InstructionV2::LoadLocal(x));
        self.emit_bit_const_u64(m3);
        self.emit_bit_u64_op(IntOp::BitAnd, span);
        self.emit(InstructionV2::LoadLocal(x));
        self.emit_bit_const_u64(2);
        self.emit_bit_u64_op(IntOp::Shr, span);
        self.emit_bit_const_u64(m3);
        self.emit_bit_u64_op(IntOp::BitAnd, span);
        self.emit_bit_u64_op(IntOp::Add, span);
        self.emit(InstructionV2::StoreLocal(x));
        // x = (x + (x >> 4)) & M4
        self.emit(InstructionV2::LoadLocal(x));
        self.emit(InstructionV2::LoadLocal(x));
        self.emit_bit_const_u64(4);
        self.emit_bit_u64_op(IntOp::Shr, span);
        self.emit_bit_u64_op(IntOp::Add, span);
        self.emit_bit_const_u64(m4);
        self.emit_bit_u64_op(IntOp::BitAnd, span);
        self.emit(InstructionV2::StoreLocal(x));
        // r = (x * K) >> (W - 8); the 32-bit form cuts the multiply's
        // above-32-bit garbage with & 0xFF (bits 24..32 hold the byte sum).
        self.emit(InstructionV2::LoadLocal(x));
        self.emit_bit_const_u64(k);
        self.emit_bit_u64_op(IntOp::Mul, span);
        self.emit_bit_const_u64(u64::from(bits - 8));
        self.emit_bit_u64_op(IntOp::Shr, span);
        if bits == 32 {
            self.emit_bit_const_u64(0xff);
            self.emit_bit_u64_op(IntOp::BitAnd, span);
        }
        Ok(())
    }

    /// Pushes `W - popcount(smear(x))` (x |= x>>{1,2,4,...}); x==0 gives W
    /// (C UB; matches LLVM ctlz with is_zero_undef=false).
    pub(super) fn emit_bit_clz(
        &mut self,
        x: usize,
        bits: u32,
        span: &Range<usize>,
    ) -> C11Result<()> {
        let sm = self.alloc_slot(&C11Type::ULong, span.clone())?;
        self.emit(InstructionV2::LoadLocal(x));
        self.emit(InstructionV2::StoreLocal(sm));
        let mut shift = 1;
        while shift < bits {
            self.emit(InstructionV2::LoadLocal(sm));
            self.emit(InstructionV2::LoadLocal(sm));
            self.emit_bit_const_u64(u64::from(shift));
            self.emit_bit_u64_op(IntOp::Shr, span);
            self.emit_bit_u64_op(IntOp::BitOr, span);
            self.emit(InstructionV2::StoreLocal(sm));
            shift *= 2;
        }
        self.emit_bit_const_u64(u64::from(bits));
        self.emit_bit_popcount(sm, bits, span)?;
        self.emit_bit_u64_op(IntOp::Sub, span);
        Ok(())
    }

    /// `t = (x & (0 - x)) - 1` masked to the width: all-ones iff x==0, else
    /// lowest-set-bit minus one. Shared by ctz and ffs.
    pub(super) fn emit_bit_low_minus_one(
        &mut self,
        x: usize,
        bits: u32,
        span: &Range<usize>,
    ) -> C11Result<usize> {
        let t = self.alloc_slot(&C11Type::ULong, span.clone())?;
        self.emit(InstructionV2::LoadLocal(x));
        self.emit_bit_const_u64(0);
        self.emit(InstructionV2::LoadLocal(x));
        self.emit_bit_u64_op(IntOp::Sub, span);
        self.emit_bit_u64_op(IntOp::BitAnd, span);
        self.emit_bit_const_u64(1);
        self.emit_bit_u64_op(IntOp::Sub, span);
        self.emit_bit_mask_width(bits, span)?;
        self.emit(InstructionV2::StoreLocal(t));
        Ok(t)
    }

    /// Pushes `(popcount(low-1) + 1) * ((x | (0-x)) >> (W-1))`: ctz+1 for
    /// x!=0; the second factor is 0 for x==0, so the defined ffs(0)==0
    /// holds (the Or is masked to the width before the shift).
    pub(super) fn emit_bit_ffs(
        &mut self,
        x: usize,
        bits: u32,
        span: &Range<usize>,
    ) -> C11Result<()> {
        let t = self.emit_bit_low_minus_one(x, bits, span)?;
        self.emit_bit_popcount(t, bits, span)?;
        self.emit_bit_const_u64(1);
        self.emit_bit_u64_op(IntOp::Add, span);
        self.emit(InstructionV2::LoadLocal(x));
        self.emit_bit_const_u64(0);
        self.emit(InstructionV2::LoadLocal(x));
        self.emit_bit_u64_op(IntOp::Sub, span);
        self.emit_bit_u64_op(IntOp::BitOr, span);
        self.emit_bit_mask_width(bits, span)?;
        self.emit_bit_const_u64(u64::from(bits - 1));
        self.emit_bit_u64_op(IntOp::Shr, span);
        self.emit_bit_u64_op(IntOp::Mul, span);
        Ok(())
    }

    /// Pushes `clz((x ^ sign_fill) & mask) - 1` on the sign-extended
    /// operand; clrsb(0) == clrsb(-1) == W-1 (clang-pinned).
    pub(super) fn emit_bit_clrsb(
        &mut self,
        x: usize,
        bits: u32,
        span: &Range<usize>,
    ) -> C11Result<()> {
        let s = self.emit_bit_sign_fill(x, span)?;
        let y = self.alloc_slot(&C11Type::ULong, span.clone())?;
        self.emit(InstructionV2::LoadLocal(x));
        self.emit(InstructionV2::LoadLocal(s));
        self.emit_bit_u64_op(IntOp::BitXor, span);
        self.emit_bit_mask_width(bits, span)?;
        self.emit(InstructionV2::StoreLocal(y));
        self.emit_bit_clz(y, bits, span)?;
        self.emit_bit_const_u64(1);
        self.emit_bit_u64_op(IntOp::Sub, span);
        Ok(())
    }

    /// Pushes `(x + sign_fill) ^ sign_fill` on the sign-extended operand
    /// (INT_MIN is UB in C; the two's-complement wrap keeps INT_MIN, same
    /// as clang -O0).
    pub(super) fn emit_bit_abs(&mut self, x: usize, span: &Range<usize>) -> C11Result<()> {
        let s = self.emit_bit_sign_fill(x, span)?;
        self.emit(InstructionV2::LoadLocal(x));
        self.emit(InstructionV2::LoadLocal(s));
        self.emit_bit_u64_op(IntOp::Add, span);
        self.emit(InstructionV2::LoadLocal(s));
        self.emit_bit_u64_op(IntOp::BitXor, span);
        Ok(())
    }

    /// `s = 0 - (x >> 63)` in a slot: all-ones iff the sign-extended
    /// operand is negative (`Shr` at ULong is logical, so `x >> 63` is the
    /// sign bit) — the sign operand of clrsb/abs.
    fn emit_bit_sign_fill(&mut self, x: usize, span: &Range<usize>) -> C11Result<usize> {
        let s = self.alloc_slot(&C11Type::ULong, span.clone())?;
        self.emit_bit_const_u64(0);
        self.emit(InstructionV2::LoadLocal(x));
        self.emit_bit_const_u64(63);
        self.emit_bit_u64_op(IntOp::Shr, span);
        self.emit_bit_u64_op(IntOp::Sub, span);
        self.emit(InstructionV2::StoreLocal(s));
        Ok(s)
    }

    pub(super) fn emit_bit_mask_width(&mut self, bits: u32, span: &Range<usize>) -> C11Result<()> {
        if bits < 64 {
            self.emit_bit_const_u64((1u64 << bits) - 1);
            self.emit_bit_u64_op(IntOp::BitAnd, span);
        }
        Ok(())
    }

    pub(super) fn emit_bit_const_u64(&mut self, bits: u64) {
        let ty = self.env.intern_ir(&C11Type::ULong);
        self.emit(InstructionV2::ConstInt { ty, bits });
    }

    pub(super) fn emit_bit_u64_op(&mut self, op: IntOp, span: &Range<usize>) {
        let ty = self.env.intern_ir(&C11Type::ULong);
        self.emit(InstructionV2::IntOpAt {
            ty,
            op,
            overflow: OverflowMode::UnsignedWrap,
            source: self.span(span),
        });
    }
}

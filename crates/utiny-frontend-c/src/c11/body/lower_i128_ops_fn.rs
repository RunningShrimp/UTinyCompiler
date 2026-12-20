//! r14 card 4: 64-bit pair operations for 128-bit integer expressions
//! (add, subtract, multiply, bitwise, negate, bit-not). Shift lowering lives
//! in `lower_i128_shift_fn.rs`.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    pub(super) fn pair_binop(
        &mut self,
        op: BinOp,
        a: (usize, usize),
        b: (usize, usize),
        span: &Range<usize>,
    ) -> C11Result<(usize, usize)> {
        match op {
            BinOp::Add => self.pair_add(a, b, span),
            BinOp::Sub => self.pair_sub(a, b, span),
            BinOp::Mul => self.pair_mul(a, b, span),
            BinOp::BitAnd => self.pair_bitwise(IntOp::BitAnd, a, b, span),
            BinOp::BitOr => self.pair_bitwise(IntOp::BitOr, a, b, span),
            BinOp::BitXor => self.pair_bitwise(IntOp::BitXor, a, b, span),
            _ => unreachable!("guarded by i128_pair_supported"),
        }
    }

    fn pair_add(
        &mut self,
        a: (usize, usize),
        b: (usize, usize),
        span: &Range<usize>,
    ) -> C11Result<(usize, usize)> {
        let (alo, ahi) = a;
        let (blo, bhi) = b;
        let lo = self.new_half_slot(span)?;
        self.load_u64(alo);
        self.load_u64(blo);
        self.emit_bin_u64(IntOp::Add, span);
        self.store_u64(lo);
        let carry = self.new_half_slot(span)?;
        self.load_u64(lo);
        self.load_u64(alo);
        self.emit_cmp_u64(CompareOpV2::Lt, span);
        self.bool_to_u64(span);
        self.store_u64(carry);
        let hi = self.new_half_slot(span)?;
        self.load_u64(ahi);
        self.load_u64(bhi);
        self.emit_bin_u64(IntOp::Add, span);
        self.load_u64(carry);
        self.emit_bin_u64(IntOp::Add, span);
        self.store_u64(hi);
        Ok((lo, hi))
    }

    fn pair_sub(
        &mut self,
        a: (usize, usize),
        b: (usize, usize),
        span: &Range<usize>,
    ) -> C11Result<(usize, usize)> {
        let (alo, ahi) = a;
        let (blo, bhi) = b;
        let lo = self.new_half_slot(span)?;
        self.load_u64(alo);
        self.load_u64(blo);
        self.emit_bin_u64(IntOp::Sub, span);
        self.store_u64(lo);
        let borrow = self.new_half_slot(span)?;
        self.load_u64(alo);
        self.load_u64(blo);
        self.emit_cmp_u64(CompareOpV2::Lt, span);
        self.bool_to_u64(span);
        self.store_u64(borrow);
        let hi = self.new_half_slot(span)?;
        self.load_u64(ahi);
        self.load_u64(bhi);
        self.emit_bin_u64(IntOp::Sub, span);
        self.load_u64(borrow);
        self.emit_bin_u64(IntOp::Sub, span);
        self.store_u64(hi);
        Ok((lo, hi))
    }

    fn pair_bitwise(
        &mut self,
        op: IntOp,
        a: (usize, usize),
        b: (usize, usize),
        span: &Range<usize>,
    ) -> C11Result<(usize, usize)> {
        let (alo, ahi) = a;
        let (blo, bhi) = b;
        let lo = self.new_half_slot(span)?;
        self.load_u64(alo);
        self.load_u64(blo);
        self.emit_bin_u64(op, span);
        self.store_u64(lo);
        let hi = self.new_half_slot(span)?;
        self.load_u64(ahi);
        self.load_u64(bhi);
        self.emit_bin_u64(op, span);
        self.store_u64(hi);
        Ok((lo, hi))
    }

    pub(super) fn pair_neg(
        &mut self,
        a: (usize, usize),
        span: &Range<usize>,
    ) -> C11Result<(usize, usize)> {
        let (lo, hi) = a;
        let nlo = self.new_half_slot(span)?;
        self.push_u64(0);
        self.load_u64(lo);
        self.emit_bin_u64(IntOp::Sub, span);
        self.store_u64(nlo);
        let borrow = self.new_half_slot(span)?;
        self.load_u64(lo);
        self.push_u64(0);
        self.emit_cmp_u64(CompareOpV2::Ne, span);
        self.bool_to_u64(span);
        self.store_u64(borrow);
        let nhi = self.new_half_slot(span)?;
        self.push_u64(0);
        self.load_u64(hi);
        self.emit_bin_u64(IntOp::Sub, span);
        self.load_u64(borrow);
        self.emit_bin_u64(IntOp::Sub, span);
        self.store_u64(nhi);
        Ok((nlo, nhi))
    }

    pub(super) fn pair_bitnot(
        &mut self,
        a: (usize, usize),
        span: &Range<usize>,
    ) -> C11Result<(usize, usize)> {
        let (lo, hi) = a;
        let nlo = self.new_half_slot(span)?;
        self.load_u64(lo);
        self.emit_bin_u64(IntOp::BitNot, span);
        self.store_u64(nlo);
        let nhi = self.new_half_slot(span)?;
        self.load_u64(hi);
        self.emit_bin_u64(IntOp::BitNot, span);
        self.store_u64(nhi);
        Ok((nlo, nhi))
    }

    fn pair_mul(
        &mut self,
        a: (usize, usize),
        b: (usize, usize),
        span: &Range<usize>,
    ) -> C11Result<(usize, usize)> {
        let (alo, ahi) = a;
        let (blo, bhi) = b;
        let (lo, p_hi) = self.mul64_pair(alo, blo, span)?;
        let hi = self.new_half_slot(span)?;
        self.load_u64(p_hi);
        self.load_u64(alo);
        self.load_u64(bhi);
        self.emit_bin_u64(IntOp::Mul, span);
        self.emit_bin_u64(IntOp::Add, span);
        self.load_u64(ahi);
        self.load_u64(blo);
        self.emit_bin_u64(IntOp::Mul, span);
        self.emit_bin_u64(IntOp::Add, span);
        self.store_u64(hi);
        Ok((lo, hi))
    }

    fn limb_shift(&mut self, v: usize, right: bool, span: &Range<usize>) -> C11Result<usize> {
        let s = self.new_half_slot(span)?;
        self.load_u64(v);
        self.push_u64(32);
        self.emit_bin_u64(if right { IntOp::Shr } else { IntOp::Shl }, span);
        self.store_u64(s);
        Ok(s)
    }

    fn limb_low(&mut self, v: usize, span: &Range<usize>) -> C11Result<usize> {
        let s = self.new_half_slot(span)?;
        self.load_u64(v);
        self.push_u64(0xffff_ffff);
        self.emit_bin_u64(IntOp::BitAnd, span);
        self.store_u64(s);
        Ok(s)
    }

    fn mul_slot(&mut self, a: usize, b: usize, span: &Range<usize>) -> C11Result<usize> {
        let s = self.new_half_slot(span)?;
        self.load_u64(a);
        self.load_u64(b);
        self.emit_bin_u64(IntOp::Mul, span);
        self.store_u64(s);
        Ok(s)
    }

    fn shifted_mask_mul(&mut self, p: usize, span: &Range<usize>) -> C11Result<usize> {
        let t = self.new_half_slot(span)?;
        self.load_u64(p);
        self.push_u64(0xffff_ffff);
        self.emit_bin_u64(IntOp::BitAnd, span);
        self.push_u64(32);
        self.emit_bin_u64(IntOp::Shl, span);
        self.store_u64(t);
        Ok(t)
    }

    /// Full 64x64 -> 128 product: (low, high) of `a * b` via 32-bit limbs.
    fn mul64_pair(&mut self, a: usize, b: usize, span: &Range<usize>) -> C11Result<(usize, usize)> {
        let a0 = self.limb_low(a, span)?;
        let a1 = self.limb_shift(a, true, span)?;
        let b0 = self.limb_low(b, span)?;
        let b1 = self.limb_shift(b, true, span)?;
        let p0 = self.mul_slot(a0, b0, span)?;
        let p1 = self.mul_slot(a0, b1, span)?;
        let p2 = self.mul_slot(a1, b0, span)?;
        let p3 = self.mul_slot(a1, b1, span)?;
        let t1 = self.shifted_mask_mul(p1, span)?;
        let t2 = self.shifted_mask_mul(p2, span)?;
        let lo_a = self.new_half_slot(span)?;
        self.load_u64(p0);
        self.load_u64(t1);
        self.emit_bin_u64(IntOp::Add, span);
        self.store_u64(lo_a);
        let c1 = self.new_half_slot(span)?;
        self.load_u64(lo_a);
        self.load_u64(p0);
        self.emit_cmp_u64(CompareOpV2::Lt, span);
        self.bool_to_u64(span);
        self.store_u64(c1);
        let lo = self.new_half_slot(span)?;
        self.load_u64(lo_a);
        self.load_u64(t2);
        self.emit_bin_u64(IntOp::Add, span);
        self.store_u64(lo);
        let c2 = self.new_half_slot(span)?;
        self.load_u64(lo);
        self.load_u64(lo_a);
        self.emit_cmp_u64(CompareOpV2::Lt, span);
        self.bool_to_u64(span);
        self.store_u64(c2);
        let hi = self.new_half_slot(span)?;
        self.load_u64(p3);
        self.load_u64(p1);
        self.push_u64(32);
        self.emit_bin_u64(IntOp::Shr, span);
        self.emit_bin_u64(IntOp::Add, span);
        self.load_u64(p2);
        self.push_u64(32);
        self.emit_bin_u64(IntOp::Shr, span);
        self.emit_bin_u64(IntOp::Add, span);
        self.load_u64(c1);
        self.emit_bin_u64(IntOp::Add, span);
        self.load_u64(c2);
        self.emit_bin_u64(IntOp::Add, span);
        self.store_u64(hi);
        Ok((lo, hi))
    }
}

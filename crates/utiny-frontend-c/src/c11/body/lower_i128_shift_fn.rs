//! r14 card 4: 128-bit left/right shifts lowered to 64-bit pair operations.
//! The shift count is a runtime value; `s & 63` is the within-word shift,
//! `s >= 64` selects the cross-word half and `s == 0` masks the cross term.

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    fn shift_common(
        &mut self,
        s: usize,
        span: &Range<usize>,
    ) -> C11Result<(usize, usize, usize, usize)> {
        let sl = self.new_half_slot(span)?;
        self.load_u64(s);
        self.push_u64(63);
        self.emit_bin_u64(IntOp::BitAnd, span);
        self.store_u64(sl);
        let ge = self.new_half_slot(span)?;
        self.load_u64(s);
        self.push_u64(64);
        self.emit_cmp_u64(CompareOpV2::Ge, span);
        self.bool_to_u64(span);
        self.store_u64(ge);
        let m64 = self.new_half_slot(span)?;
        self.push_u64(0);
        self.load_u64(ge);
        self.emit_bin_u64(IntOp::Sub, span);
        self.store_u64(m64);
        let nz_bit = self.new_half_slot(span)?;
        self.load_u64(s);
        self.push_u64(0);
        self.emit_cmp_u64(CompareOpV2::Ne, span);
        self.bool_to_u64(span);
        self.store_u64(nz_bit);
        let nz = self.new_half_slot(span)?;
        self.push_u64(0);
        self.load_u64(nz_bit);
        self.emit_bin_u64(IntOp::Sub, span);
        self.store_u64(nz);
        let inv = self.new_half_slot(span)?;
        self.push_u64(u64::MAX);
        self.load_u64(m64);
        self.emit_bin_u64(IntOp::BitXor, span);
        self.store_u64(inv);
        Ok((sl, m64, nz, inv))
    }

    fn cross_shift(&mut self, sl: usize, span: &Range<usize>) -> C11Result<usize> {
        let camt = self.new_half_slot(span)?;
        self.push_u64(64);
        self.load_u64(sl);
        self.emit_bin_u64(IntOp::Sub, span);
        self.push_u64(63);
        self.emit_bin_u64(IntOp::BitAnd, span);
        self.store_u64(camt);
        Ok(camt)
    }

    pub(super) fn pair_shift(
        &mut self,
        op: BinOp,
        a: (usize, usize),
        right: &Expr,
        signed: bool,
        span: &Range<usize>,
    ) -> C11Result<(usize, usize)> {
        let aty = self.lower_expr_decayed(right)?;
        let aspan = right.span();
        if !aty.is_integer() {
            return Err(c11_error(
                self.file,
                aspan.clone(),
                "E-TYPE-OPERATOR",
                "type_check",
                "shift requires integer operands",
            ));
        }
        self.emit_implicit_convert(&aty, &C11Type::ULong, &aspan)?;
        let s = self.new_half_slot(span)?;
        self.store_u64(s);
        let (sl, m64, nz, inv) = self.shift_common(s, span)?;
        let camt = self.cross_shift(sl, span)?;
        let (lo, hi) = a;
        if op == BinOp::Shl {
            let lo_shl = self.new_half_slot(span)?;
            self.load_u64(lo);
            self.load_u64(sl);
            self.emit_bin_u64(IntOp::Shl, span);
            self.store_u64(lo_shl);
            let cross = self.new_half_slot(span)?;
            self.load_u64(lo);
            self.load_u64(camt);
            self.emit_bin_u64(IntOp::Shr, span);
            self.load_u64(nz);
            self.emit_bin_u64(IntOp::BitAnd, span);
            self.store_u64(cross);
            let out_lo = self.new_half_slot(span)?;
            self.load_u64(lo_shl);
            self.load_u64(inv);
            self.emit_bin_u64(IntOp::BitAnd, span);
            self.store_u64(out_lo);
            let out_hi = self.new_half_slot(span)?;
            self.load_u64(hi);
            self.load_u64(sl);
            self.emit_bin_u64(IntOp::Shl, span);
            self.load_u64(cross);
            self.emit_bin_u64(IntOp::BitOr, span);
            self.load_u64(inv);
            self.emit_bin_u64(IntOp::BitAnd, span);
            self.load_u64(lo_shl);
            self.load_u64(m64);
            self.emit_bin_u64(IntOp::BitAnd, span);
            self.emit_bin_u64(IntOp::BitOr, span);
            self.store_u64(out_hi);
            return Ok((out_lo, out_hi));
        }
        let hi_log = self.new_half_slot(span)?;
        self.load_u64(hi);
        self.load_u64(sl);
        self.emit_bin_u64(IntOp::Shr, span);
        self.store_u64(hi_log);
        let hi_arith = if signed {
            let sslot = self.new_half_slot(span)?;
            self.load_u64(hi);
            self.u64_to_i64(span);
            self.load_u64(sl);
            self.u64_to_i64(span);
            self.emit_bin_i64(IntOp::Shr, span);
            self.i64_to_u64(span);
            self.store_u64(sslot);
            Some(sslot)
        } else {
            None
        };
        let hi_use = hi_arith.unwrap_or(hi_log);
        let cross = self.new_half_slot(span)?;
        self.load_u64(lo);
        self.load_u64(sl);
        self.emit_bin_u64(IntOp::Shr, span);
        self.load_u64(hi);
        self.load_u64(camt);
        self.emit_bin_u64(IntOp::Shl, span);
        self.load_u64(nz);
        self.emit_bin_u64(IntOp::BitAnd, span);
        self.emit_bin_u64(IntOp::BitOr, span);
        self.store_u64(cross);
        let out_lo = self.new_half_slot(span)?;
        self.load_u64(cross);
        self.load_u64(inv);
        self.emit_bin_u64(IntOp::BitAnd, span);
        self.load_u64(hi_use);
        self.load_u64(m64);
        self.emit_bin_u64(IntOp::BitAnd, span);
        self.emit_bin_u64(IntOp::BitOr, span);
        self.store_u64(out_lo);
        let out_hi = self.new_half_slot(span)?;
        if let Some(arith) = hi_arith {
            let sign_mask = self.new_half_slot(span)?;
            self.push_u64(0);
            self.load_u64(hi);
            self.push_u64(63);
            self.emit_bin_u64(IntOp::Shr, span);
            self.emit_bin_u64(IntOp::Sub, span);
            self.store_u64(sign_mask);
            self.load_u64(arith);
            self.load_u64(inv);
            self.emit_bin_u64(IntOp::BitAnd, span);
            self.load_u64(sign_mask);
            self.load_u64(m64);
            self.emit_bin_u64(IntOp::BitAnd, span);
            self.emit_bin_u64(IntOp::BitOr, span);
            self.store_u64(out_hi);
        } else {
            self.load_u64(hi_log);
            self.load_u64(inv);
            self.emit_bin_u64(IntOp::BitAnd, span);
            self.store_u64(out_hi);
        }
        Ok((out_lo, out_hi))
    }
}

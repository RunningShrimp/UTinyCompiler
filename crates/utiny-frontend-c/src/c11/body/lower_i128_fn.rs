//! r14 card 4: frontend lowering of `__int128` / `unsigned __int128`
//! rvalue arithmetic. The kernel's `mul_u64_u32_add_u64_shr` in
//! include/vdso/math64.h is the only 128-bit computation in the config-l3
//! kernel and the RP17 only-error of 131 TUs.
//!
//! IR v2 scalar integers cap at 64 bits, so a 128-bit rvalue is evaluated as
//! two `unsigned long` halves carried in temporary locals and lowered to
//! ordinary 64-bit IR operations (`lower_i128_ops_fn.rs`,
//! `lower_i128_shift_fn.rs`). A tree is accepted only when every leaf is a
//! narrow value converted to 128 bits (or another supported 128-bit
//! rvalue); a 128-bit memory lvalue (`*(const u128 *)p`) is read as a pair
//! (`lower_i128_load_fn.rs`). Stored 128-bit objects (local, parameter,
//! global, member) stay rejected with `E-ABI-INT128-UNSUPPORTED` by
//! `int128_guard_fn.rs`. The entry point is an explicit cast to a narrower
//! integer type (`(u64)(...)`).

use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    fn is_i128(ty: &C11Type) -> bool {
        matches!(ty.strip_aligned(), C11Type::Int128 | C11Type::UInt128)
    }

    pub(super) fn is_i128_type(ty: &C11Type) -> bool {
        Self::is_i128(ty)
    }

    /// Whether `e` is a 128-bit rvalue tree the pair lowering accepts.
    pub(super) fn i128_pair_supported(&mut self, e: &Expr) -> bool {
        self.pair_supported(e)
    }

    fn narrow_ok(&self, ty: &C11Type) -> bool {
        !Self::is_i128(ty) && ty.is_integer()
    }

    fn static_is_signed_i128(&mut self, e: &Expr) -> bool {
        match self.expr_static_ty(e) {
            Some(ty) => matches!(ty.strip_aligned(), C11Type::Int128),
            None => false,
        }
    }

    fn operand_supported(&mut self, e: &Expr) -> bool {
        match self.expr_static_ty(e) {
            Some(ty) if Self::is_i128(&ty) => self.pair_supported(e),
            Some(ty) => self.narrow_ok(&ty),
            None => false,
        }
    }

    fn pair_supported(&mut self, e: &Expr) -> bool {
        let Some(ty) = self.expr_static_ty(e) else {
            return false;
        };
        if !Self::is_i128(&ty) {
            return false;
        }
        match e {
            Expr::Cast(_, inner, _) => match self.expr_static_ty(inner) {
                Some(ity) if Self::is_i128(&ity) => self.pair_supported(inner),
                Some(ity) => self.narrow_ok(&ity),
                None => false,
            },
            Expr::Deref(inner, _) => self.i128_deref_supported(inner),
            Expr::Unary(UnaryOp::Plus | UnaryOp::Neg | UnaryOp::BitNot, inner, _) => {
                self.pair_supported(inner)
            }
            Expr::Binary(op, l, r, _) => match op {
                BinOp::Shl | BinOp::Shr => {
                    self.pair_supported(l)
                        && self.expr_static_ty(r).is_some_and(|rt| self.narrow_ok(&rt))
                }
                BinOp::Add
                | BinOp::Sub
                | BinOp::Mul
                | BinOp::BitAnd
                | BinOp::BitOr
                | BinOp::BitXor => self.operand_supported(l) && self.operand_supported(r),
                _ => false,
            },
            _ => false,
        }
    }

    pub(super) fn new_half_slot(&mut self, span: &Range<usize>) -> C11Result<usize> {
        self.alloc_slot(&C11Type::ULong, span.clone())
    }

    pub(super) fn push_u64(&mut self, bits: u64) {
        let ty = self.env.table.u64_id();
        self.emit(InstructionV2::ConstInt { ty, bits });
    }

    pub(super) fn load_u64(&mut self, slot: usize) {
        self.emit(InstructionV2::LoadLocal(slot));
    }

    pub(super) fn store_u64(&mut self, slot: usize) {
        self.emit(InstructionV2::StoreLocal(slot));
    }

    pub(super) fn emit_bin_u64(&mut self, op: IntOp, span: &Range<usize>) {
        let ty = self.env.table.u64_id();
        self.emit(InstructionV2::IntOpAt {
            ty,
            op,
            overflow: OverflowMode::UnsignedWrap,
            source: self.span(span),
        });
    }

    pub(super) fn emit_bin_i64(&mut self, op: IntOp, span: &Range<usize>) {
        let ty = self.env.table.i64_id();
        self.emit(InstructionV2::IntOpAt {
            ty,
            op,
            overflow: OverflowMode::Wrapping,
            source: self.span(span),
        });
    }

    pub(super) fn emit_cmp_u64(&mut self, op: CompareOpV2, span: &Range<usize>) {
        let ty = self.env.table.u64_id();
        self.emit(InstructionV2::CompareAt {
            ty,
            op,
            source: self.span(span),
        });
    }

    pub(super) fn bool_to_u64(&mut self, span: &Range<usize>) {
        let from = self.env.table.bool_id();
        let to = self.env.table.u64_id();
        self.emit(InstructionV2::CastAt {
            from,
            to,
            mode: CastMode::BoolToInt,
            source: self.span(span),
        });
    }

    pub(super) fn u64_to_i64(&mut self, span: &Range<usize>) {
        let from = self.env.table.u64_id();
        let to = self.env.table.i64_id();
        self.emit(InstructionV2::CastAt {
            from,
            to,
            mode: CastMode::IntToInt,
            source: self.span(span),
        });
    }

    pub(super) fn i64_to_u64(&mut self, span: &Range<usize>) {
        let from = self.env.table.i64_id();
        let to = self.env.table.u64_id();
        self.emit(InstructionV2::CastAt {
            from,
            to,
            mode: CastMode::IntToInt,
            source: self.span(span),
        });
    }

    /// Evaluates a narrow integer expression and extends it to a 128-bit
    /// pair: signed sources sign-extend, unsigned and `_Bool` zero-extend.
    fn lower_narrow_pair(&mut self, e: &Expr, span: &Range<usize>) -> C11Result<(usize, usize)> {
        let ty = self.lower_expr_decayed(e)?;
        let lo = self.new_half_slot(span)?;
        let hi = self.new_half_slot(span)?;
        if ty.is_poisoned() {
            self.push_u64(0);
            self.store_u64(lo);
            self.push_u64(0);
            self.store_u64(hi);
            return Ok((lo, hi));
        }
        let signed = ty.int_info(self.env).is_some_and(|(_, s)| s);
        if signed {
            self.emit_implicit_convert(&ty, &C11Type::Long, &e.span())?;
            self.i64_to_u64(span);
            self.store_u64(lo);
            self.push_u64(0);
            self.load_u64(lo);
            self.push_u64(63);
            self.emit_bin_u64(IntOp::Shr, span);
            self.emit_bin_u64(IntOp::Sub, span);
            self.store_u64(hi);
        } else {
            self.emit_implicit_convert(&ty, &C11Type::ULong, &e.span())?;
            self.store_u64(lo);
            self.push_u64(0);
            self.store_u64(hi);
        }
        Ok((lo, hi))
    }

    /// Lowers a 128-bit operand: a pair-supported rvalue tree, or a narrow
    /// expression extended to 128 bits.
    pub(super) fn lower_i128_operand(
        &mut self,
        e: &Expr,
        span: &Range<usize>,
    ) -> C11Result<(usize, usize)> {
        match self.expr_static_ty(e) {
            Some(ty) if Self::is_i128(&ty) => self.lower_i128_pair(e),
            _ => self.lower_narrow_pair(e, span),
        }
    }

    /// Evaluates a pair-supported 128-bit rvalue into (lo, hi) `u64` locals.
    pub(super) fn lower_i128_pair(&mut self, e: &Expr) -> C11Result<(usize, usize)> {
        match e {
            Expr::Cast(_, inner, cspan) => match self.expr_static_ty(inner) {
                Some(ity) if Self::is_i128(&ity) => self.lower_i128_pair(inner),
                _ => self.lower_narrow_pair(inner, cspan),
            },
            Expr::Unary(op, inner, uspan) => {
                let pair = self.lower_i128_pair(inner)?;
                match op {
                    UnaryOp::Plus => Ok(pair),
                    UnaryOp::Neg => self.pair_neg(pair, uspan),
                    UnaryOp::BitNot => self.pair_bitnot(pair, uspan),
                    _ => unreachable!("guarded by i128_pair_supported"),
                }
            }
            Expr::Binary(op, l, r, bspan) => match op {
                BinOp::Shl | BinOp::Shr => {
                    let pair = self.lower_i128_pair(l)?;
                    let signed = self.static_is_signed_i128(l);
                    self.pair_shift(*op, pair, r, signed, bspan)
                }
                _ => {
                    let a = self.lower_i128_operand(l, bspan)?;
                    let b = self.lower_i128_operand(r, bspan)?;
                    self.pair_binop(*op, a, b, bspan)
                }
            },
            Expr::Deref(inner, span) => self.lower_i128_memory_load(inner, span),
            _ => unreachable!("guarded by i128_pair_supported"),
        }
    }
}

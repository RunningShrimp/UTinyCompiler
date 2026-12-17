//! GNU checked-arithmetic builtins (`__builtin_{add,sub,mul}_overflow(a, b,
//! d)`) for the `c11-native/0.5` profile, split out of `lower_call.rs` to
//! keep that dispatcher within budget.
//!
//! Semantics (clang/gcc differential truth table, K-11 S1c 2026-12-17): the
//! operands are combined with unbounded precision, the result wraps to the
//! type pointed to by `d` (stored through it), and the return value reports
//! the wrap. Lowering evaluates each argument once into a slot and emits a
//! straight-line wrap/detect sequence in the unsigned (ULong) or signed
//! (LongLong) 64-bit domain — plain `IntOpAt`/`CompareAt`/`CastAt`
//! instructions every backend already understands; no new IR opcode, and no
//! branch is needed because divisors are normalized to keep every division
//! defined.

use super::*;

fn overflow_op(name: &str) -> Option<IntOp> {
    match name {
        "__builtin_add_overflow" => Some(IntOp::Add),
        "__builtin_sub_overflow" => Some(IntOp::Sub),
        "__builtin_mul_overflow" => Some(IntOp::Mul),
        _ => None,
    }
}

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Lowers one of the three overflow builtins; returns `Bool`.
    pub(super) fn lower_overflow_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        span: &Range<usize>,
    ) -> C11Result<C11Type> {
        let Some(op) = overflow_op(name) else {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-C11-CALL-TYPE",
                "type_check",
                format!("{name} is not an overflow builtin"),
            ));
        };
        if args.len() != 3 {
            return Err(c11_error(
                self.file,
                span.clone(),
                "E-C11-CALL-TYPE",
                "type_check",
                format!("{name} takes exactly three arguments"),
            ));
        }
        // The result type comes from the third argument's pointee (clang
        // rule); lowering `&out` marks the out-param initialized, which also
        // clears the overflow.h `E-CHECK-UNINIT-READ` cascade.
        let dty = self.lower_expr(&args[2])?;
        let res_ty = match &dty {
            C11Type::Pointer { target, .. } => (**target).clone(),
            _ => {
                return Err(c11_error(
                    self.file,
                    args[2].span(),
                    "E-C11-CALL-TYPE",
                    "type_check",
                    format!("the third argument of {name} must be a pointer"),
                ));
            }
        };
        let Some((width, signed)) = res_ty.int_info(self.env) else {
            return Err(c11_error(
                self.file,
                args[2].span(),
                "E-C11-CALL-TYPE",
                "type_check",
                format!("the third argument of {name} must point to an integer type"),
            ));
        };
        let w = u32::from(width.bits());
        let domain_ty = if signed {
            C11Type::LongLong
        } else {
            C11Type::ULong
        };
        let domain_ir = self.env.intern_ir(&domain_ty);
        let d_ir = self.env.intern_ir(&dty);
        let mut operand_slots = [usize::MAX; 2];
        for (idx, arg) in args.iter().take(2).enumerate() {
            let aty = self.lower_expr(arg)?;
            if !aty.is_integer() {
                return Err(c11_error(
                    self.file,
                    arg.span(),
                    "E-C11-CALL-TYPE",
                    "type_check",
                    format!("argument {} of {name} must be an integer", idx + 1),
                ));
            }
            self.emit_implicit_convert(&aty, &domain_ty, &arg.span())?;
            let slot = self.alloc_slot(&domain_ty, arg.span())?;
            self.emit(InstructionV2::StoreLocal(slot));
            operand_slots[idx] = slot;
        }
        let slot_a = operand_slots[0];
        let slot_b = operand_slots[1];
        let slot_d = self.alloc_slot(&dty, args[2].span())?;
        self.emit(InstructionV2::StoreLocal(slot_d));

        let r = self.emit_domain_binop(op, &domain_ty, slot_a, slot_b, span)?;
        let (rt, ov) = if signed {
            self.emit_signed_detect(op, w, &domain_ty, slot_a, slot_b, r, span)?
        } else {
            self.emit_unsigned_detect(op, w, slot_a, slot_b, r, span)?
        };
        // The wrap/detect sequences leave nothing on the operand stack: they
        // slot every intermediate (StoreLocal consumes; LoadLocal reloads).

        // `*d = (T)rt` (bit-pattern reinterpretation), then the flag.
        self.emit(InstructionV2::LoadLocal(slot_d));
        self.emit(InstructionV2::LoadLocal(rt));
        let res_ir = self.env.intern_ir(&res_ty);
        if res_ir != domain_ir {
            self.emit(InstructionV2::CastAt {
                from: domain_ir,
                to: res_ir,
                mode: CastMode::IntToInt,
                source: self.span(span),
            });
        }
        self.emit(InstructionV2::StorePtrAt {
            ptr_ty: d_ir,
            volatile: false,
            atomic: false,
            source: self.span(span),
        });
        self.emit(InstructionV2::LoadLocal(ov));
        Ok(C11Type::Bool)
    }

    /// `r = a <op> b` in the 64-bit domain (wrapping), kept in a slot.
    fn emit_domain_binop(
        &mut self,
        op: IntOp,
        domain_ty: &C11Type,
        slot_a: usize,
        slot_b: usize,
        span: &Range<usize>,
    ) -> C11Result<usize> {
        let ty = self.env.intern_ir(domain_ty);
        self.emit(InstructionV2::LoadLocal(slot_a));
        self.emit(InstructionV2::LoadLocal(slot_b));
        self.emit(InstructionV2::IntOpAt {
            ty,
            op,
            overflow: OverflowMode::Wrapping,
            source: self.span(span),
        });
        let slot = self.alloc_slot(domain_ty, span.clone())?;
        self.emit(InstructionV2::StoreLocal(slot));
        Ok(slot)
    }

    /// Wrap the domain value to `w` bits, keeping the result in a slot
    /// (`w == 64` reuses `r`). StoreLocal consumes, so nothing leaks onto
    /// the operand stack either way.
    fn emit_mask_w(
        &mut self,
        domain_ty: &C11Type,
        r: usize,
        w: u32,
        span: &Range<usize>,
    ) -> C11Result<usize> {
        if w < 64 {
            self.emit(InstructionV2::LoadLocal(r));
            self.emit_const_domain(domain_ty, (1u64 << w) - 1);
            self.emit_domain_op(domain_ty, IntOp::BitAnd, span);
            let rt = self.alloc_slot(domain_ty, span.clone())?;
            self.emit(InstructionV2::StoreLocal(rt));
            Ok(rt)
        } else {
            Ok(r)
        }
    }

    /// Unsigned wrap/detect (domain ULong). add: `(r & mask) != r`, at 64
    /// bits `r < a`; sub: `b > a`; mul: `(a != 0) & ((r & mask) / (a + (a ==
    /// 0)) != b)` with the divisor normalized so the division is defined.
    fn emit_unsigned_detect(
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
    fn emit_signed_detect(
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

    fn emit_const_domain(&mut self, domain_ty: &C11Type, bits: u64) {
        let ty = self.env.intern_ir(domain_ty);
        self.emit(InstructionV2::ConstInt { ty, bits });
    }

    fn emit_domain_op(&mut self, domain_ty: &C11Type, op: IntOp, span: &Range<usize>) {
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

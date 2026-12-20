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
//! defined. The wrap/detect emitters and the shared domain emit helpers live
//! in the companion module `lower_overflow_detect_fn`.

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
        // Store the out-pointer immediately: leaving it pending while args[0]
        // and args[1] lower would break when either contains a branchy
        // statement expression (the kernel `max()` shape, E-IR-SHAPE).
        let slot_d = self.alloc_slot(&dty, args[2].span())?;
        self.emit(InstructionV2::StoreLocal(slot_d));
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
    pub(super) fn emit_mask_w(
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
}
